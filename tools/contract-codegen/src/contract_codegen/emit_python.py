"""The Python client's request and response types, and its one method per operation.

The types are `TypedDict`s and unions of them rather than classes with
constructors, and that is what makes the pass-through property true by
construction: what a method answers **is** the document the server sent, parsed
and handed on, so there is nothing between the two for a field to be
transformed in.
"""

from __future__ import annotations

import json

from contract_codegen import version
from contract_codegen.banner import banner
from contract_codegen.doc import wrapped
from contract_codegen.examples import is_hold_refusal, is_ledger_refusal
from contract_codegen.model import (
    ACTOR_PARAMETER,
    ENVELOPE,
    KIND_FIELD,
    PAYLOAD_FIELD,
    Alias,
    AnyValue,
    Contract,
    Declaration,
    Enumeration,
    Field,
    ListOf,
    MapOf,
    Nullable,
    Operation,
    Parameter,
    Ref,
    Scalar,
    Struct,
    TypeExpr,
    Union,
    Variant,
    shape_table,
)
from contract_codegen.naming import (
    NAME_DIRECTIVE,
    NAMED_FOR_WHAT_IS_ASKED,
    method_name,
    pascal,
    python_identifier,
)
from contract_codegen.walk import ABSENT, DECLINED_STATUS, EventStep, LiveStep

#: What each scalar of the contracts is in Python.
SCALARS = {"string": "str", "number": "float", "integer": "int", "boolean": "bool", "null": "None"}


def type_name(shape: TypeExpr) -> str:
    """One shape, as Python spells it."""
    match shape:
        case Ref(name):
            return name
        case Scalar(kind):
            return SCALARS[kind]
        case ListOf(item):
            return f"list[{type_name(item)}]"
        case MapOf(value):
            return f"dict[str, {type_name(value)}]"
        case Nullable(inner):
            return f"{type_name(inner)} | None"
        case AnyValue():
            return "object"
    msg = f"{shape!r} is not a shape Python is generated for"
    raise TypeError(msg)


def docstring(summary: str, description: str, indent: str) -> list[str]:
    """One description, as a Python docstring.

    The summary is generated and the contracts' own words follow it after a
    blank line. That shape rather than the description alone, because a
    description whose first sentence wraps would put two lines where the lint
    this repository runs requires a summary and a blank line.
    """
    lines = [f'{indent}"""{summary}']
    body = wrapped(description, indent)
    if body:
        lines.append("")
        lines.extend(f"{indent}{line}".rstrip() for line in body)
    lines.append(f'{indent}"""')
    return lines


def comment(text: str, indent: str) -> list[str]:
    """One description, as the comment above a field."""
    return [f"{indent}#{f' {line}' if line else ''}" for line in wrapped(text, indent)]


def _annotation(entry: Field) -> str:
    """One property's own annotation, marked absent-able where it may be absent."""
    declared = type_name(entry.type)
    return declared if entry.required else f"NotRequired[{declared}]"


def _fields(fields: tuple[Field, ...], indent: str) -> list[str]:
    """Every property of an object, as the body of a `TypedDict`.

    Raises:
        TypeError: If a property is spelled as something Python reserves, which
            no `TypedDict` written this way could carry.
    """
    lines: list[str] = []
    for entry in fields:
        if not python_identifier(entry.name):
            msg = f"`{entry.name}` is not a name a generated `TypedDict` can carry"
            raise TypeError(msg)
        lines.extend(comment(entry.doc, indent))
        lines.append(f"{indent}{entry.name}: {_annotation(entry)}")
    if not lines:
        lines.append(f"{indent}pass")
    return lines


def _functional(name: str, doc: str, fields: tuple[Field, ...]) -> list[str]:
    """One object a property of which Python reserves, as a functional `TypedDict`.

    A class body cannot declare a property spelled `from`, so the object is
    declared by the call form, which takes each name as a string. The call is
    evaluated at import, unlike a class body's annotations under the module's
    postponed evaluation, so each annotation is written as a string too and
    may name a type declared below it.
    """
    lines = [*comment(f"`{name}`, as the contracts declare it.", "")]
    described = comment(doc, "")
    if described:
        lines.append("#")
        lines.extend(described)
    lines.append(f"{name} = TypedDict(")
    lines.append(f'    "{name}",')
    lines.append("    {")
    for entry in fields:
        lines.extend(comment(entry.doc, "        "))
        lines.append(f'        "{entry.name}": "{_annotation(entry)}",')
    lines.append("    },")
    lines.append(")")
    return lines


def _literal(values: list[str]) -> str:
    """One closed set of strings, as Python spells it."""
    return "Literal[" + ", ".join(f'"{value}"' for value in values) + "]"


def _variant_class(union: str, variant: Variant, base: str, tag_field: str) -> list[str]:
    """One arm of a union that carries something, as a `TypedDict` of its own."""
    name = f"{union}{pascal(variant.tag)}"
    lines = [f"class {name}({base}):"]
    lines.extend(docstring(f"The `{variant.tag}` arm of `{union}`.", variant.doc, "    "))
    if tag_field:
        lines.append(f"    {tag_field}: {_literal([variant.tag])}")
        lines.extend(_fields(variant.fields, "    "))
    elif variant.payload is not None:
        lines.append(f"    {variant.tag}: {type_name(variant.payload)}")
    else:
        lines.append(f"    {variant.tag}: {name}Payload")
    return lines


def _payload_class(union: str, variant: Variant) -> list[str]:
    """What one externally tagged arm carries, as a `TypedDict` of its own."""
    name = f"{union}{pascal(variant.tag)}Payload"
    lines = [f"class {name}(TypedDict):"]
    lines.extend(
        docstring(f"What the `{variant.tag}` arm of `{union}` carries.", variant.doc, "    ")
    )
    lines.extend(_fields(variant.fields, "    "))
    return lines


def _alias(name: str, value: str) -> str:
    """One named type, as an alias every interpreter the wheel supports parses.

    Written as a `TypeAlias` assignment rather than a `type` statement, which no
    interpreter before 3.12 parses: the client's floor is the first interpreter
    carrying `tomllib`, which it reads its version with from a checkout. The
    value is evaluated at import, so it may only name what is declared above it:
    a union's arms, which precede it, and `str` and `Literal`.
    """
    return f"{name}: TypeAlias = {value}"


def _union_alias(name: str, variants: tuple[Variant, ...]) -> str:
    """One union, as the alias a caller annotates with."""
    units = [variant.tag for variant in variants if variant.unit]
    arms = [f"{name}{pascal(variant.tag)}" for variant in variants if not variant.unit]
    if units:
        arms.append(_literal(units))
    return _alias(name, " | ".join(arms))


def _declaration(declaration: Declaration) -> list[str]:
    """One named type of the contracts, as Python declares it."""
    match declaration:
        case Alias(name, target, doc):
            return [
                *comment(doc, ""),
                _alias(name, type_name(target)),
            ]
        case Enumeration(name, doc, values):
            return [
                *comment(doc, ""),
                _alias(name, _literal([value for value, _ in values])),
            ]
        case Struct(name, doc, fields, variants, tag_field) if tag_field:
            lines = [f"class {name}Common(TypedDict):"]
            lines.extend(
                docstring(
                    f"What every arm of `{name}` carries beside its own payload.",
                    doc,
                    "    ",
                )
            )
            lines.extend(_fields(fields, "    "))
            lines.append("")
            lines.append("")
            for variant in variants:
                lines.extend(_variant_class(name, variant, f"{name}Common", tag_field))
                lines.append("")
                lines.append("")
            lines.append(f"# {name}, as the contracts declare it.")
            lines.append(_union_alias(name, variants))
            return lines
        case Struct(name, doc, fields, _, _) if not all(
            python_identifier(entry.name) for entry in fields
        ):
            return _functional(name, doc, fields)
        case Struct(name, doc, fields, _, _):
            lines = [f"class {name}(TypedDict):"]
            lines.extend(docstring(f"`{name}`, as the contracts declare it.", doc, "    "))
            lines.extend(_fields(fields, "    "))
            return lines
        case Union(name, doc, variants, tag_field):
            lines: list[str] = []
            for variant in variants:
                if variant.unit:
                    continue
                if not tag_field and variant.payload is None:
                    lines.extend(_payload_class(name, variant))
                    lines.append("")
                    lines.append("")
                lines.extend(_variant_class(name, variant, "TypedDict", tag_field))
                lines.append("")
                lines.append("")
            lines.extend(comment(doc, ""))
            lines.append(_union_alias(name, variants))
            return lines
        case _:  # pragma: no cover - the model declares no fifth kind
            msg = f"{declaration!r} is not a declaration Python is generated for"
            raise TypeError(msg)


def _argument(parameter: Parameter, identifiers: frozenset[str] = frozenset()) -> str:
    """One value a generated method takes, as Python declares it.

    An identifier travels as text, and the server describes it as a string; one
    the contracts declare a type for — a `spool_id` is a `SpoolId` — is
    declared as that type, so a caller's checker reads which identifier a method
    takes.
    """
    named = pascal(parameter.name)
    identified = (
        parameter.name.endswith("_id")
        and parameter.carried == Scalar("string")
        and named in identifiers
    )
    shape = named if identified else type_name(parameter.carried)
    if parameter.optional:
        return f"{parameter.name}: {shape} | None = None"
    return f"{parameter.name}: {named if identified else type_name(parameter.type)}"


#: The directive every generated call through the published client carries.
#:
#: The published Python client is synchronous by design and ships no async
#: counterpart, so the judged rule asking for an async client at a network
#: boundary is answered once, in `suppressions.toml`, for every call the
#: generator writes rather than site by site as operations are added.
ASYNC_DIRECTIVE = "# llmlint: ignore[async_typed_clients_at_boundaries] See suppressions.toml."

#: The region each generated live-walk test function sits in: the slow tier is
#: its own directory under its own target rather than a marker inside the fast
#: one, and a line-scoped directive on the signature covers none of the steps
#: the walk calls, which grow with the contract.
TIER_BLOCK = (
    "# llmlint: ignore-block[test_tiers_split_by_project_not_by_marker] See suppressions.toml."
)
TIER_BLOCK_END = "# llmlint: ignore-end[test_tiers_split_by_project_not_by_marker]"


def _string(text: str) -> str:
    """One string literal, formatted only when it interpolates something.

    An operation whose path takes no value — the prints listing — is a plain
    literal, because an f-string with nothing to interpolate is a finding of the
    client's own linter.
    """
    return f'f"{text}"' if "{" in text else f'"{text}"'


def _query_text(named: str, carried: TypeExpr) -> str:
    """One query value as the text the server reads it from.

    A flag is spelled `true` or `false` as the server reads it, rather than as
    Python's own `str` spells one.
    """
    if carried == Scalar("boolean"):
        return f'"true" if {named} else "false"'
    return f"str({named})"


def _target(operation: Operation) -> str:
    """The request target one call is made to, as Python builds it."""
    path = operation.path
    for parameter in operation.parameters:
        if parameter.located == "path":
            path = path.replace(f"{{{parameter.name}}}", f"{{{parameter.name}}}")
    return path


def _method(operation: Operation, identifiers: frozenset[str] = frozenset()) -> list[str]:
    """One operation, as the Python client's own method."""
    supplied = operation.supplied()
    arguments = ", ".join(["self", *(_argument(parameter, identifiers) for parameter in supplied)])
    lines = [f"    # {NAME_DIRECTIVE}"] if operation.name in NAMED_FOR_WHAT_IS_ASKED else []
    spelled = method_name(operation.name, "python")
    lines.append(f"    def {spelled}({arguments}) -> {operation.answer}:")
    raises = [
        "UnreachableError: If nothing answered at the configured address.",
        "UnreadableError: If the supervisor answered something this client cannot read.",
        "RefusedError: If the supervisor will not do what it was asked.",
    ]
    if operation.mutating:
        raises.insert(0, "NoReasonError: If the reason is absent or is nothing but whitespace.")
        raises.append(
            "RejectedError: If the policy refused the action. It carries the reason, "
            "the value asked for and the range allowed."
        )
    lines.append(f'        """Call `{operation.name}` on the configured supervisor.')
    lines.append("")
    lines.append("        Raises:")
    for said in raises:
        for index, line in enumerate(wrapped(said, "            ")):
            lines.append(f"            {line}" if index == 0 else f"                {line}")
    lines.append('        """')
    if operation.mutating:
        lines.append("        reason_given(reason)")
    lines.append(f"        target = {_string(_target(operation))}")

    query = [parameter for parameter in supplied if parameter.located == "query"]
    lines.append("        asked: list[tuple[str, str]] = []")
    for parameter in query:
        lines.append(f"        if {parameter.name} is not None:")
        if parameter.repeated and isinstance(parameter.carried, ListOf):
            # A value the description says is repeated travels once per item.
            lines.append(f"            for value in {parameter.name}:")
            text = _query_text("value", parameter.carried.item)
            lines.append(f'                asked.append(("{parameter.name}", {text}))')
        else:
            text = _query_text(parameter.name, parameter.carried)
            lines.append(f'            asked.append(("{parameter.name}", {text}))')

    body = [parameter for parameter in operation.parameters if parameter.located == "body"]
    if body:
        lines.append("        sending: dict[str, object] = {}")
        for parameter in body:
            if parameter.name == ACTOR_PARAMETER:
                lines.append(f'        sending["{parameter.name}"] = self.actor')
            elif parameter.optional:
                lines.append(f"        if {parameter.name} is not None:")
                lines.append(f'            sending["{parameter.name}"] = {parameter.name}')
            else:
                lines.append(f'        sending["{parameter.name}"] = {parameter.name}')
    else:
        lines.append("        sending = None")
    lines.append(f"        {ASYNC_DIRECTIVE}")
    lines.append(
        f'        answered = self.call("{operation.method}", target, asked, sending, '
        f'"{operation.answer}")'
    )
    lines.append("        # `call` has held the answer to the type `operations.json` declares")
    lines.append("        # for it, so this cast names that type.")
    lines.append(f"        return cast({operation.answer}, answered)")
    return lines


def _kind_table(contract: Contract) -> list[str]:
    """The table from kind name to payload type, and the accessor that reads it.

    One mapping from every kind the server declares to the `TypedDict` its
    payload is, and one function answering an event's payload as that type —
    for a matching kind, with one overload per kind so a caller's annotation
    narrows — and `None` for any other, a kind a newer server writes included.
    """
    if not contract.event_kinds:
        return []
    lines = [
        *comment(
            "Every kind the server declares a payload type for, and the type each "
            f"payload has. A kind this client does not know flows through `{ENVELOPE}` "
            "untouched, and is in no table.",
            "",
        ),
        "EVENT_PAYLOAD_TYPES: dict[str, type] = {",
        *(f'    "{kind.name}": {kind.payload},' for kind in contract.event_kinds),
        "}",
        "",
        "",
    ]
    for kind in contract.event_kinds:
        lines += [
            "@overload",
            f'def payload_of(event: {ENVELOPE}, kind: Literal["{kind.name}"]) '
            f"-> {kind.payload} | None: ...",
            "",
            "",
        ]
    lines += [
        "@overload",
        f"def payload_of(event: {ENVELOPE}, kind: str) -> object | None: ...",
        "",
        "",
        f"def payload_of(event: {ENVELOPE}, kind: str) -> object | None:",
        *docstring(
            "The payload of one event as the type its kind declares, or `None`.",
            "`None` for an event of any other kind — one this client knows or one "
            "it does not. No validation beyond the kind's name: the payload is the "
            "document the server sent, handed on as the type the table says it is.",
            "    ",
        ),
        f'    if event["{KIND_FIELD}"] != kind:',
        "        return None",
        f'    return event["{PAYLOAD_FIELD}"]',
        "",
        "",
    ]
    return lines


def _contract_version() -> list[str]:
    """`CONTRACT_VERSION`, read at import time from the workspace this module sits in.

    Nothing here states a version: a checkout reports its own workspace's, and
    the wheel a release publishes carries the release version as a literal
    stamped over everything between the two markers.
    """
    manifest = version.manifest_from(version.PYTHON_MODULE)
    return [
        *comment(
            "The version of the server contract these types were generated from. A "
            "published wheel reports the release version it was built at; used from "
            "a checkout, this module reports that checkout's workspace version, and "
            "refuses to import when it cannot read one.",
            "",
        ),
        f"# {version.BEGIN}",
        "def _workspace_version() -> str:",
        *docstring(
            "The `[workspace.package]` version of the tree this module sits in.",
            "Raises `ImportError` naming the manifest when it cannot be read or "
            "declares no version, rather than answering a guess.",
            "    ",
        ),
        "    import re",
        "    import tomllib",
        "    from pathlib import Path",
        "",
        f'    manifest = (Path(__file__).resolve().parent / "{manifest}").resolve()',
        "    try:",
        '        with manifest.open("rb") as handle:',
        "            declared = tomllib.load(handle)",
        "    except (OSError, tomllib.TOMLDecodeError) as error:",
        "        msg = (",
        '            f"printobserver_sdk reads CONTRACT_VERSION from the workspace manifest "',
        '            f"{manifest}, which could not be read: {error}"',
        "        )",
        "        raise ImportError(msg) from error",
        '    workspace = declared.get("workspace")',
        '    package = workspace.get("package") if isinstance(workspace, dict) else None',
        '    found = package.get("version") if isinstance(package, dict) else None',
        "    shaped = (",
        *(f'        r"{piece}"' for piece in version.VERSION_PATTERN_PIECES),
        "    )",
        "    if not isinstance(found, str) or not re.fullmatch(shaped, found):",
        "        msg = (",
        '            f"printobserver_sdk reads CONTRACT_VERSION from the workspace manifest "',
        '            f"{manifest}, which declares no [workspace.package] version a release "',
        '            f"could carry: {found!r}"',
        "        )",
        "        raise ImportError(msg)",
        "    return found",
        "",
        "",
        "CONTRACT_VERSION: str = _workspace_version()",
        f"# {version.END}",
    ]


def _shape_table(contract: Contract) -> list[str]:
    """Every declaration, as the client checks a document against it.

    Written as the JSON it is, inside one string read once on import, so the
    table is the generator's own text rather than a second rendering of it.
    """
    table = json.dumps(shape_table(contract), indent=1, sort_keys=True)
    return [
        *comment(
            "Every declaration of the contracts, as the client checks a document "
            "against its declared type: generated from the same declarations as "
            "every type above.",
            "",
        ),
        "SHAPES: dict[str, object] = json.loads(",
        '    """',
        *table.splitlines(),
        '"""',
        ")",
        "",
        "",
    ]


def emit(contract: Contract) -> str:
    """The whole generated module of the Python client."""
    typing_names = ["Literal", "NotRequired", "TypeAlias", "TypedDict", "cast"]
    if contract.event_kinds:
        typing_names.append("overload")
    lines = [
        '"""' + banner("", "the Python client's request and response types").lstrip(),
        '"""',
        "",
        "from __future__ import annotations",
        "",
        "import json",
        f"from typing import {', '.join(sorted(typing_names))}",
        "",
        "from printobserver_sdk._surface import GeneratedSurface, reason_given",
        "",
        *_contract_version(),
        "",
        "# Every operation this client exposes a method for, which is every operation",
        "# the server declares and no other.",
        "OPERATION_NAMES: tuple[str, ...] = (",
        *(f'    "{operation.name}",' for operation in contract.operations),
        ")",
        "",
        "",
    ]
    for declaration in contract.declarations:
        lines.extend(_declaration(declaration))
        lines.append("")
        lines.append("")

    lines.extend(_kind_table(contract))
    lines.extend(_shape_table(contract))

    lines.append("class GeneratedClient(GeneratedSurface):")
    lines.extend(
        docstring(
            "One method per operation the server declares.",
            "Every method here is generated from the checked-in description of "
            "the server's own operations. The transport, the configuration and "
            "the error vocabulary are hand-written, and this class is written "
            "against them.",
            "    ",
        )
    )
    lines.append("")
    # The identifiers the contracts declare a type of their own for, which a
    # method taking one declares it as.
    identifiers = frozenset(
        declaration.name
        for declaration in contract.declarations
        if isinstance(declaration, Alias) and declaration.name.endswith("Id")
    )
    for operation in contract.operations:
        lines.extend(_method(operation, identifiers))
        lines.append("")
    return "\n".join(lines) + "\n"


#: How wide a piece of one embedded document is. The formatter lays adjacent
#: string pieces out to fit the line, and it will not split one that does not —
#: so a document that arrived as one long string would be the one line in the
#: generated walk the line-length lint refuses.
DOCUMENT_PIECE = 60


def literal(document: str) -> str:
    """One embedded document, as a Python expression the formatter can lay out."""
    pieces = [
        document[start : start + DOCUMENT_PIECE]
        for start in range(0, len(document), DOCUMENT_PIECE)
    ]
    return " ".join(f"'{piece}'" for piece in pieces) if pieces else "''"


def _python_argument(parameter: Parameter, value: object) -> str:
    """One value the walk calls a Python method with, as Python writes it."""
    from contract_codegen.walk import document

    shape = parameter.carried
    match shape:
        case Scalar("string"):
            return f'"{value}"'
        case Scalar("boolean"):
            return str(value)
        case Scalar("number") | Scalar("integer"):
            return str(value)
        case Ref(name):
            return f"cast({name}, json.loads({literal(document(value))}))"
        case ListOf(Scalar("string")):
            return json.dumps(value)

    msg = f"{parameter!r} is not a value a Python walk can supply"
    raise TypeError(msg)


def emit_walk(contract: Contract) -> str:
    """The whole generated walk of the Python client."""
    from contract_codegen.walk import REASON_PARAMETER as REASON_NAME
    from contract_codegen.walk import actor, document, event_step, plan

    events = event_step(contract)
    named = sorted(
        {
            parameter.carried.name
            for operation in contract.operations
            for parameter in operation.supplied()
            if isinstance(parameter.carried, Ref)
        }
        | {"Actor"}
        | ({"EVENT_PAYLOAD_TYPES", "payload_of", events.known_type} if events else set())
    )
    # ruff orders a module's names constants first, then classes, then functions.
    named = sorted(
        named, key=lambda name: (0 if name.isupper() else 1 if name[0].isupper() else 2, name)
    )
    lines = [
        '"""'
        + banner("", "the Python client's walk over every operation the server declares").lstrip(),
        "",
        *wrapped(
            "Every method this client exposes is driven here against a stub host on a "
            "real socket: what the host received is asserted against what the operation "
            "declares, and what the method answered is asserted to carry, field for "
            "field, exactly the document the host sent. A client that transformed a "
            "value on the way out fails that equality rather than needing a probe that "
            "guesses how it transformed it."
        ),
        "",
        *wrapped(
            "Every value of a named contract shape is the contract's own example "
            "document, parsed and cast to that shape: a parse answers an untyped value, "
            "and the cast names the shape the example was drawn from rather than "
            "converting anything. What the host received is then compared with the "
            "example field for field, so an example that is not that shape fails there "
            "rather than being hidden by the cast."
        ),
        '"""',
        "",
        "from __future__ import annotations",
        "",
        "import json",
        "from typing import cast",
        "",
        "from host import Host",
        "from printobserver_sdk import Client, NoReasonError, RejectedError",
        f"from printobserver_sdk.contract import {', '.join(named)}",
        "from repo_checks.expect import equal, truth",
        "",
        "#: The actor every client of this walk acts as.",
        f"ACTOR = cast(Actor, json.loads({literal(actor(contract))}))",
        "",
        "",
    ]

    for step in plan(contract):
        call = ", ".join(_python_argument(parameter, value) for parameter, value in step.arguments)
        lines += [
            f"def test_{step.name}_sends_what_it_declares_and_answers_what_was_sent() -> None:",
            f'    """`{step.name}` sends what it declares and answers what the server sent."""',
            f"    answer = json.loads({literal(document(step.answer))})",
            "",
            "    with Host(200, answer) as host:",
            "        client = Client(host.address, ACTOR)",
            f"        {ASYNC_DIRECTIVE}",
            f"        answered = client.{method_name(step.name, 'python')}({call})",
            "        received = host.received()",
            "",
            f'    equal(received.method, "{step.method}")',
            f'    equal(received.target, "{step.target}")',
        ]
        if step.body is None:
            lines.append('    equal(received.body, "")')
        else:
            lines += [
                "    equal(",
                "        json.loads(received.body),",
                f"        json.loads({literal(document(step.body))}),",
                '        describing="what this call sent",',
                "    )",
            ]
        lines += [
            '    equal(answered, answer, describing="what this call answered")',
            "",
            "",
        ]

        if step.rejection is not None:
            lines += [
                f"def test_{step.name}_surfaces_the_policys_own_refusal() -> None:",
                f'    """`{step.name}` surfaces the policy\'s own refusal, typed."""',
                f"    refusal = json.loads({literal(document(step.rejection))})",
                "",
                "    with Host(409, refusal) as host:",
                "        client = Client(host.address, ACTOR)",
                "        try:",
                f"            {ASYNC_DIRECTIVE}",
                f"            client.{method_name(step.name, 'python')}({call})",
                "        except RejectedError as refused:",
                *(
                    [
                        "            equal(refused.requested, None)",
                        "            equal(refused.allowed, None)",
                        "            truth(",
                        "                isinstance(refused.reason, dict)",
                        '                and "spool_refused" in refused.reason,',
                        '                describing="the ledger\'s refusal itself to be carried",',
                        "            )",
                    ]
                    if is_ledger_refusal(step.rejection)
                    else [
                        "            equal(refused.requested, None)",
                        "            equal(refused.allowed, None)",
                        "            truth(",
                        "                isinstance(refused.reason, dict)",
                        '                and "actor_may_not_request" in refused.reason,',
                        '                describing="the refusal itself to be carried",',
                        "            )",
                    ]
                    if is_hold_refusal(step.rejection)
                    else [
                        "            equal(refused.requested, 1.5)",
                        '            equal(refused.allowed, {"min": 0.5, "max": 1.25})',
                        "            truth(",
                        "                isinstance(refused.reason, dict)",
                        '                and "out_of_bounds" in refused.reason,',
                        '                describing="the refusal itself to be carried",',
                        "            )",
                    ]
                ),
                "            equal(refused.answer, refusal)",
                "        else:",
                '            truth(False, describing="the policy\'s refusal to arrive as one")',
                "",
                "",
            ]

        if step.operation.mutating:
            lines += [
                f"def test_{step.name}_makes_no_request_when_the_reason_is_empty() -> None:",
                f'    """`{step.name}` refuses a call with no reason before it is made."""',
            ]
            for spelled, said in (('""', "an absent reason"), ('"   "', "a blank reason")):
                blank = ", ".join(
                    spelled if parameter.name == REASON_NAME else _python_argument(parameter, value)
                    for parameter, value in step.arguments
                )
                lines += [
                    "    with Host(200, {}) as host:",
                    "        client = Client(host.address, ACTOR)",
                    "        try:",
                    f"            client.{method_name(step.name, 'python')}({blank})",
                    "        except NoReasonError:",
                    "            pass",
                    "        else:",
                    f'            truth(False, describing="{said} to be refused")',
                    "",
                    f'        equal(host.requests(), 0, describing="what {said} sent")',
                ]
            lines += ["", ""]
    if events is not None:
        lines.extend(_python_event_walk(events))
    return "\n".join(lines).rstrip("\n") + "\n"


def _python_event_walk(events: EventStep) -> list[str]:
    """The walk over the kind table: a known kind reads, an unknown one flows through."""
    from contract_codegen.walk import document

    call = ", ".join(
        _python_argument(parameter, value) for parameter, value in events.step.arguments
    )
    spelled = method_name(events.step.name, "python")
    return [
        f"def test_{events.step.name}_carries_a_known_and_an_unknown_kind_through_the_kind_table() "
        "-> None:",
        *docstring(
            f"`{events.step.name}` drives the kind table over a known and an unknown kind.",
            "Both events come back with their kind and payload preserved; the known "
            "one's payload reads as its type through the table, and the unknown one's "
            "accessor answers nothing while its opaque payload is still there.",
            "    ",
        ),
        f"    answer = json.loads({literal(document(events.answer))})",
        "",
        "    with Host(200, answer) as host:",
        "        client = Client(host.address, ACTOR)",
        f"        {ASYNC_DIRECTIVE}",
        f"        answered = client.{spelled}({call})",
        "",
        '    equal(answered, answer, describing="the two events, carried through untouched")',
        f'    known, unknown = answered["{events.field}"]',
        f'    equal(known["{KIND_FIELD}"], "{events.known_kind}")',
        f'    read = payload_of(known, "{events.known_kind}")',
        "    equal(",
        "        read,",
        f"        json.loads({literal(document(events.known['payload']))}),",
        '        describing="the known kind\'s payload, read through the table",',
        "    )",
        f'    equal(unknown["{KIND_FIELD}"], "{events.unknown["kind"]}")',
        f'    equal(payload_of(unknown, "{events.known_kind}"), None)',
        "    equal(",
        f'        unknown["{PAYLOAD_FIELD}"],',
        f"        json.loads({literal(document(events.unknown['payload']))}),",
        '        describing="the opaque payload of a kind this client does not know",',
        "    )",
        f'    equal(EVENT_PAYLOAD_TYPES["{events.known_kind}"], {events.known_type})',
        "    truth(",
        f'        "{events.unknown["kind"]}" not in EVENT_PAYLOAD_TYPES,',
        '        describing="a kind no client knows to be in no table",',
        "    )",
        "",
        "",
    ]


#: How each token the real-supervisor walk supplies a value with is written in
#: Python. Anything not here is written out as it stands.
LIVE_TOKENS = {
    "world.print_id": "world.print_id",
    "world.image_id": "world.image_id",
    "world.event_id": "world.event_id",
    "world.file_name": "world.file_name",
    "manifest": "manifest(world)",
    "reason": "REASON",
    "disposition:continue": '"continue"',
    "outcome:interrupted": '"interrupted"',
    "bool:false": "False",
    "bool:true": "True",
    "world.spool_id": "world.spool_id",
    "world.read_at": "world.read_at",
    "absent": "None",
}


def _live_argument(token: str) -> str:
    """One value the real walk calls a Python method with."""
    from contract_codegen.walk import live_kinds, live_text

    text = live_text(token)
    if text is not None:
        return json.dumps(text)
    kinds = live_kinds(token)
    if kinds is not None:
        return json.dumps(kinds)
    return LIVE_TOKENS.get(token, token)


def _live_target(step: LiveStep) -> str:
    """The request target one real call must reach, as Python builds it."""
    from contract_codegen.walk import live_query

    path = step.operation.path
    for parameter in step.operation.parameters:
        if parameter.located == "path":
            path = path.replace(f"{{{parameter.name}}}", f"{{world.{parameter.name}}}")
    asked = [
        f"{one.name}={{world.{one.world}}}" if one.world else f"{one.name}={one.text}"
        for one in live_query(step)
    ]
    return _string(f"{path}?{'&'.join(asked)}" if asked else path)


def _live_body(step: LiveStep) -> list[str]:
    """What the supervisor must have received in the body of one real call."""
    body = [parameter for parameter in step.operation.parameters if parameter.located == "body"]
    if not body:
        return [f'    equal(seen.body, "", describing="what `{step.name}` sent")']
    supplied = {parameter.name: given for parameter, given in step.arguments}
    lines = ["    sent = json.loads(seen.body)"]
    for parameter in body:
        if parameter.name == "actor":
            lines.append(
                f'    equal(sent["actor"], "operator", describing="who `{step.name}` acted as")'
            )
            continue
        token = supplied.get(parameter.name)
        if token is None or token == ABSENT:
            continue
        lines.append(
            f"    equal(\n"
            f'        sent["{parameter.name}"],\n'
            f"        {_live_argument(token)},\n"
            f'        describing="the `{parameter.name}` `{step.name}` sent",\n'
            f"    )"
        )
    return lines


def _live_refused_step(step: LiveStep, call: str, spelled: str) -> list[str]:
    """One step of the real walk the policy answers with its stated rejection."""
    return [
        f"def step_{step.name}(client: Client, world: Supervisor, proxy: Proxy) -> None:",
        f'    """`{step.name}`, answered by a real supervisor\'s policy as `{step.refused}`."""',
        f'    ready(client, world.print_id, "{step.state}")',
        "",
        "    try:",
        f"        {ASYNC_DIRECTIVE}",
        f"        client.{spelled}({call})",
        "    except RejectedError as refused:",
        "        truth(",
        "            isinstance(refused.reason, dict)",
        f'            and "{step.refused}" in refused.reason,',
        f'            describing="`{step.name}` to be refused as `{step.refused}`",',
        "        )",
        "        seen = proxy.last()",
        f'        equal(seen.method, "{step.method}", describing="`{step.name}`")',
        f'        equal(seen.target, {_live_target(step)}, describing="`{step.name}`")',
        f'        equal(seen.status, 409, describing="`{step.name}`")',
        *(f"    {line}" for line in _live_body(step)),
        f'        same("{step.name}", refused.answer, seen.answer)',
        "    else:",
        f'        truth(False, describing="`{step.name}` to be refused")',
        "",
        "",
    ]


def _live_declined_step(step: LiveStep, call: str, spelled: str) -> list[str]:
    """One step of the real walk the server declines in its own error shape."""
    said = json.dumps(step.declined)
    return [
        f"def step_{step.name}(client: Client, world: Supervisor, proxy: Proxy) -> None:",
        f'    """`{step.name}`, declined by a real supervisor for want of what it needs."""',
        f'    ready(client, world.print_id, "{step.state}")',
        "",
        "    try:",
        f"        {ASYNC_DIRECTIVE}",
        f"        client.{spelled}({call})",
        "    except RefusedError as declined:",
        f'        equal(declined.status, {DECLINED_STATUS}, describing="`{step.name}`")',
        f'        equal(declined.detail, {said}, describing="`{step.name}` declined")',
        "        seen = proxy.last()",
        f'        equal(seen.method, "{step.method}", describing="`{step.name}`")',
        f'        equal(seen.target, {_live_target(step)}, describing="`{step.name}`")',
        f'        equal(seen.status, {DECLINED_STATUS}, describing="`{step.name}`")',
        *(f"    {line}" for line in _live_body(step)),
        "    else:",
        f'        truth(False, describing="`{step.name}` to be declined")',
        "",
        "",
    ]


def emit_live(contract: Contract) -> str:
    """The whole generated walk of the Python client, against a real supervisor."""
    from contract_codegen.walk import REASON, plan_live, rejected_live

    steps = plan_live(contract)
    lines = [
        '"""'
        + banner(
            "", "the Python client's walk over every operation, against a real supervisor"
        ).lstrip(),
        "",
        *wrapped(
            "Every method this client exposes is driven against the **real** "
            "printobserver supervisor — the program this repository builds, over the "
            "OctoPrint `just octoprint-up` started, holding a print and a stored image "
            "the supervisor's own ingress opened. A recording proxy sits in front of it, "
            "so what each assertion is against is the request that supervisor received "
            "and the answer it actually sent."
        ),
        "",
        *wrapped(
            "The order is the one a real machine admits: a printer is a state machine "
            "and the policy refuses an action that is not valid from where it is. It "
            "ends with the machine printing, where the bring-up left it."
        ),
        '"""',
        "",
        "from __future__ import annotations",
        "",
        "import json",
        "import time",
        "from collections.abc import Iterator",
        "from dataclasses import replace",
        "from typing import cast",
        "",
        "import pytest",
        "from live import PATIENCE_SECONDS, Proxy, same",
        "from printobserver_sdk import Client, RefusedError, RejectedError",
        "from printobserver_sdk.contract import JobManifest",
        "# llmlint: ignore[expensive_tests_stay_behind_their_own_edge] See suppressions.toml.",
        "from repo_checks.expect import equal, truth",
        "from supervisor_world import Standing, Supervisor",
        "",
        "#: The reason every mutating call of this walk carries.",
        f'REASON = "{REASON}"',
        "",
        "",
        "def manifest(world: Supervisor) -> JobManifest:",
        '    """The manifest this walk writes and starts a print under.',
        "",
        "    It narrows nothing: what the walk needs is every adjustment the envelope",
        "    allows to be answered, and a narrowing here would refuse one for a reason",
        "    that is not what this walk is about.",
        '    """',
        "    return cast(",
        "        JobManifest,",
        "        {",
        '            "file_name": world.file_name,',
        '            "material": "PLA",',
        '            "nozzle_diameter_mm": 0.4,',
        '            "slicer_profile": "the walk over every operation",',
        '            "sheet": "smooth-pei",',
        '            "allowed": {},',
        '            "metadata": {},',
        "        },",
        "    )",
        "",
        "",
        "def ready(client: Client, print_id: str, wanted: str) -> None:",
        '    """Wait until the machine reports the state one step needs.',
        "",
        "    A real printer is a state machine and the policy refuses an action that is",
        "    not valid from where it is, so a walk that went on regardless would assert",
        "    against a machine that was somewhere else.",
        "",
        "    Raises:",
        "        AssertionError: If it does not, saying what it reported instead.",
        '    """',
        "    if not wanted:",
        "        return",
        "    deadline = time.monotonic() + PATIENCE_SECONDS",
        '    last: object = "nothing was reported"',
        "    while time.monotonic() < deadline:",
        '        printer = client.status(print_id).get("printer")',
        "        if printer is not None:",
        '            last = printer["connection"]',
        "            if last == wanted:",
        "                return",
        "        time.sleep(0.5)",
        '    message = f"the machine reported {last!r} and the next step needs `{wanted}`"',
        "    raise AssertionError(message)",
        "",
        "",
        "def warmed(client: Client, print_id: str) -> None:",
        '    """Wait until tool 0 reads no more than 5 C below its target.',
        "",
        "    As a person warms a nozzle before asking for a resume: a printer that",
        "    holds no pause of its own does not warm it on resume, and a colder one",
        "    is refused.",
        "",
        "    Raises:",
        "        AssertionError: If it does not, saying what it read instead.",
        '    """',
        "    deadline = time.monotonic() + PATIENCE_SECONDS",
        '    last: object = "nothing was reported"',
        "    while time.monotonic() < deadline:",
        f"        {ASYNC_DIRECTIVE}",
        '        printer = client.status(print_id).get("printer")',
        '        tools = printer["tools"] if printer is not None else []',
        "        if tools:",
        '            actual = (tools[0].get("actual_c") or {}).get("value")',
        '            target = (tools[0].get("target_c") or {}).get("value")',
        "            if actual is not None and target is not None and actual >= target - 5.0:",
        "                return",
        '            last = f"{actual} C against a target of {target} C"',
        "        time.sleep(0.5)",
        '    message = f"the nozzle read {last}, and a resume needs it warm"',
        "    raise AssertionError(message)",
        "",
        "",
        "@pytest.fixture(scope='module')",
        "def world(tmp_path_factory: pytest.TempPathFactory) -> Iterator[Supervisor]:",
        '    """A real supervisor over the scripted `OctoPrint`, held up for this module."""',
        '    with Standing(tmp_path_factory.mktemp("live")) as supervisor:',
        "        yield supervisor",
        "",
        "",
    ]

    for step in steps:
        call = ", ".join(_live_argument(token) for _, token in step.arguments)
        spelled = method_name(step.name, "python")
        if step.refused:
            lines += _live_refused_step(step, call, spelled)
            continue
        if step.declined:
            lines += _live_declined_step(step, call, spelled)
            continue
        lines += [
            f"def step_{step.name}(client: Client, world: Supervisor, proxy: Proxy) -> "
            f"{'Supervisor' if step.follows else 'None'}:",
            f'    """`{step.name}`, answered by a real supervisor."""',
            f'    ready(client, world.print_id, "{step.state}")',
            *(["    warmed(client, world.print_id)"] if step.warmed else []),
            "",
            f"    {ASYNC_DIRECTIVE}",
            f"    answered = client.{spelled}({call})",
            "",
            "    seen = proxy.last()",
            f'    equal(seen.method, "{step.method}", describing="`{step.name}`")',
            f'    equal(seen.target, {_live_target(step)}, describing="`{step.name}`")',
            f'    equal(seen.status, 200, describing="`{step.name}`")',
            *_live_body(step),
            f'    same("{step.name}", answered, seen.answer)',
            *(
                ['    return replace(world, print_id=answered["record"]["print_id"])']
                if step.follows
                else []
            ),
            "",
            "",
        ]

    lines += [
        TIER_BLOCK,
        "# llmlint: ignore[expensive_tests_stay_behind_their_own_edge] See suppressions.toml.",
        "def test_every_method_is_answered_by_a_real_supervisor(",
        "    world: Supervisor,",
        ") -> None:",
        '    """Every method, answered by a real supervisor, in the one order it admits."""',
        "    with Proxy(world.server) as proxy:",
        "        # llmlint: ignore[async_typed_clients_at_boundaries] See suppressions.toml.",
        '        client = Client(proxy.url, "operator", world.credential)',
        *(
            f"        {'world = ' if step.follows else ''}step_{step.name}(client, world, proxy)"
            for step in steps
        ),
        "",
        "        truth(",
        f"            proxy.calls() >= {len(steps)},",
        '            describing="every call to have gone through the proxy",',
        "        )",
        TIER_BLOCK_END,
        "",
        "",
    ]

    lines += [
        "def about_the_running_print(client: Client, world: Supervisor) -> Supervisor:",
        '    """The world, about the print the machine is running when it runs one.',
        "",
        "    The policy refuses an action against an ended print before it asks whether",
        "    the actor may request it at all, so a refusal for the grant is asked of the",
        "    print the machine is running rather than of one a read has ended.",
        '    """',
        f"    {ASYNC_DIRECTIVE}",
        '    active = client.prints().get("active")',
        "    return replace(world, print_id=active) if active else world",
        "",
        "",
    ]

    for step in rejected_live(contract):
        call = ", ".join(_live_argument(token) for _, token in step.arguments)
        spelled = method_name(step.name, "python")
        lines += [
            f"def refused_{step.name}(client: Client, world: Supervisor, proxy: Proxy) -> None:",
            f'    """`{step.name}`, refused by a real supervisor\'s own policy."""',
            "    try:",
            f"        {ASYNC_DIRECTIVE}",
            f"        client.{spelled}({call})",
            "    except RejectedError as refused:",
            "        truth(",
            "            isinstance(refused.reason, dict)",
            '            and "actor_may_not_request" in refused.reason,',
            f'            describing="`{step.name}` to be refused for the grant",',
            "        )",
            "        seen = proxy.last()",
            f'        equal(seen.status, 409, describing="`{step.name}`")',
            f'        same("{step.name}", refused.answer, seen.answer)',
            "    else:",
            f'        truth(False, describing="`{step.name}` to be refused")',
            "",
            "",
        ]

    lines += [
        TIER_BLOCK,
        "# llmlint: ignore[expensive_tests_stay_behind_their_own_edge] See suppressions.toml.",
        "def test_every_action_is_refused_as_a_typed_rejection(",
        "    tmp_path_factory: pytest.TempPathFactory,",
        ") -> None:",
        '    """Every action, refused by a real supervisor\'s own policy, typed.',
        "",
        "    One client acting as the operator, the one identity its credential is,",
        "    against a supervisor whose envelope grants the operator nothing, about the",
        "    print its machine is running. The policy takes that decision before it looks",
        "    at the state, the interval or the bounds, so every action is refused from",
        "    wherever the machine happens to be, and nothing moves.",
        '    """',
        "    with (",
        '        Standing(tmp_path_factory.mktemp("refusing"), refusing=True) as world,',
        "        Proxy(world.server) as proxy,",
        "    ):",
        "        # llmlint: ignore[async_typed_clients_at_boundaries] See suppressions.toml.",
        '        client = Client(proxy.url, "operator", world.credential)',
        "        world = about_the_running_print(client, world)",
        *(f"        refused_{step.name}(client, world, proxy)" for step in rejected_live(contract)),
        TIER_BLOCK_END,
    ]
    return "\n".join(lines).rstrip("\n") + "\n"
