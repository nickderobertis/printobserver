"""The Rust client's request and response types, and its one method per operation."""

from __future__ import annotations

import json

from contract_codegen.banner import banner
from contract_codegen.doc import wrapped
from contract_codegen.examples import is_hold_refusal, is_ledger_refusal, is_recovery_refusal
from contract_codegen.model import (
    ACTOR_PARAMETER,
    ENVELOPE,
    KIND_FIELD,
    PAYLOAD_FIELD,
    REASON_PARAMETER,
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
)
from contract_codegen.naming import (
    NAME_DIRECTIVE,
    NAMED_FOR_WHAT_IS_ASKED,
    method_name,
    pascal,
    rust_identifier,
)
from contract_codegen.walk import ABSENT, DECLINED_STATUS, EventStep, LiveStep

#: The line a generated refusal test reads the range allowed through.
ALLOWED_RANGE = "        rejection.allowed.as_ref().map(|range| (range.min, range.max)),"

#: What each scalar of the contracts is in Rust.
SCALARS = {
    "string": "String",
    "number": "f64",
    "integer": "i64",
    "boolean": "bool",
    "null": "()",
}

#: What every generated shape derives. `Eq` is not among them: the contracts
#: carry temperatures and factors, and a float has no total equality.
DERIVES = "#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]"


def type_name(shape: TypeExpr) -> str:
    """One shape, as Rust spells it."""
    match shape:
        case Ref(name):
            return name
        case Scalar(kind):
            return SCALARS[kind]
        case ListOf(item, _, length) if length is not None:
            return f"[{type_name(item)}; {length}]"
        case ListOf(item):
            return f"Vec<{type_name(item)}>"
        case MapOf(value):
            return f"BTreeMap<String, {type_name(value)}>"
        case Nullable(inner):
            return f"Option<{type_name(inner)}>"
        case AnyValue():
            return "serde_json::Value"
    msg = f"{shape!r} is not a shape Rust is generated for"
    raise TypeError(msg)


def doc_lines(text: str, indent: str = "") -> list[str]:
    """One description, as a Rust documentation comment.

    Wrapped here rather than left to the formatter: `rustfmt` reflows code and
    leaves comments exactly as it found them, so a description the contracts
    write as one long sentence would be one long line in three clients.
    """
    return [f"{indent}///{f' {line}' if line else ''}" for line in wrapped(text, indent)]


#: The directive above a generated list the schema bounds as never empty.
NON_EMPTY_DIRECTIVE = "// llmlint: ignore[invalid_states_unrepresentable] See suppressions.toml."

#: The directive written above a field the schema marks as held in step with
#: another, which two independent generated fields cannot be.
PAIRED_DIRECTIVE = "// llmlint: ignore[invalid_states_unrepresentable] See suppressions.toml."

#: The directive written above a boolean the schema marks as a two-valued fact,
#: carrying over the declaring field's own directive.
TWO_VALUED_DIRECTIVE = "// llmlint: ignore[invalid_states_unrepresentable] See suppressions.toml."

#: The directive written above an alias of a string or a number its schema
#: constrains, which a client alias does not enforce: the generator has no
#: validated scalar type yet in any of the three clients.
ALIAS_DIRECTIVE = "// llmlint: ignore[invalid_states_unrepresentable] See suppressions.toml."

#: The directive written above an alias of a number its schema bounds: the
#: alias neither represents nor checks the bound, and the server's own type is
#: what refuses a value outside it.
BOUNDED_NUMBER_DIRECTIVE = (
    "// llmlint: ignore[invalid_states_unrepresentable, boundary_inputs_validated] "
    "See suppressions.toml."
)

#: The directive written above a struct the schema marks a fixed flat answer,
#: whose independent public fields only the server holds to each other.
FIXED_FLAT_DIRECTIVE = "// llmlint: ignore[invalid_states_unrepresentable] See suppressions.toml."

#: The directive written above a string field the schema marks
#: `x-unchecked-text`, carrying over the declaring field's own directive.
UNCHECKED_DIRECTIVE = "// llmlint: ignore[invalid_states_unrepresentable] See suppressions.toml."


PRESENT = "present"
"""The deserializer of a field whose null is sent: whatever was sent, as sent."""

SENT = "Sent"
"""How a paired struct reads the sibling it is held to: left out, null, or a value."""


def _sent() -> list[str]:
    """The three ways a field can arrive, which a paired struct's form as sent reads."""
    return [
        *doc_lines("One field of an answer as it was sent: left out, sent as null, or a value."),
        "#[derive(Default)]",
        f"enum {SENT}<T> {{",
        "    /// Left out.",
        "    #[default]",
        "    Absent,",
        "    /// Sent as null.",
        "    Null,",
        "    /// Sent as a value.",
        "    Value(T),",
        "}",
        "",
        f"impl<'de, T: Deserialize<'de>> Deserialize<'de> for {SENT}<T> {{",
        "    fn deserialize<D: serde::Deserializer<'de>>(",
        "        deserializer: D,",
        "    ) -> Result<Self, D::Error> {",
        "        Ok(Option::<T>::deserialize(deserializer)?.map_or(Self::Null, Self::Value))",
        "    }",
        "}",
        "",
    ]


def _present() -> list[str]:
    """The one helper a field whose null is sent deserializes through.

    Serde reads a null into the outer option as absence; this reads it into the
    inner one, since a field present at all is what calls it.
    """
    return [
        *doc_lines("A field that was sent, null included, as what was sent."),
        f"fn {PRESENT}<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>",
        "where",
        "    D: serde::Deserializer<'de>,",
        "    T: Deserialize<'de>,",
        "{",
        "    T::deserialize(deserializer).map(Some)",
        "}",
        "",
    ]


def _declared_fields(declaration: Declaration) -> tuple[Field, ...]:
    """Every field one declaration carries, its arms' own included."""
    match declaration:
        case Struct(_, _, fields, variants, _):
            return fields + tuple(entry for variant in variants for entry in variant.fields)
        case Union(_, _, variants, _):
            return tuple(entry for variant in variants for entry in variant.fields)
        case _:
            return ()


def _sends_null(contract: Contract) -> bool:
    """Whether any field the contract declares is one whose null is sent."""
    return any(
        entry.null_is_sent
        for declaration in contract.declarations
        for entry in _declared_fields(declaration)
    )


def _field(entry: Field, indent: str, *, public: bool = True) -> list[str]:
    """One property of an object, as a Rust field.

    A field of an enum's own arm is not public: an arm's fields take the
    enum's visibility, and Rust refuses a visibility spelled on one.
    """
    declared = type_name(entry.type)
    lines = doc_lines(entry.doc, indent)
    if isinstance(entry.type, ListOf) and entry.type.non_empty and entry.type.length is None:
        # A list the schema says is never empty is a `Vec` here, which can be:
        # the generator has no non-empty type yet, and suppressions.toml says so.
        lines.append(f"{indent}{NON_EMPTY_DIRECTIVE}")
    if entry.paired_with:
        # Two fields held in step are two independent fields of the struct;
        # what refuses a mismatched pair is the struct's own reading, through
        # the form as sent that `_paired_struct` writes beside it.
        lines.append(f"{indent}{PAIRED_DIRECTIVE}")
    if entry.two_valued_fact:
        # A yes-or-no fact both of whose answers are real; the declaring
        # field's own suppression says why, and this one carries it over.
        lines.append(f"{indent}{TWO_VALUED_DIRECTIVE}")
    if entry.unchecked_text:
        # A string the server judges in a check of its own rather than at the
        # body; the declaring field's own suppression says why.
        lines.append(f"{indent}{UNCHECKED_DIRECTIVE}")
    if not entry.required and entry.null_is_sent:
        # Absent, null and a value are three answers here, so the outer option
        # is whether it was sent and the inner whether it was null.
        declared = f"Option<{declared}>"
        lines.append(
            f'{indent}#[serde(default, skip_serializing_if = "Option::is_none", '
            f'deserialize_with = "{PRESENT}")]'
        )
    elif not entry.required:
        # A value the answer did not carry has to come back out absent rather
        # than as null: a client whose re-serialization differs from what the
        # server sent is one that changed the answer on the way through.
        if not declared.startswith("Option<"):
            declared = f"Option<{declared}>"
        lines.append(f'{indent}#[serde(default, skip_serializing_if = "Option::is_none")]')
    visibility = "pub " if public else ""
    lines.append(f"{indent}{visibility}{rust_identifier(entry.name)}: {declared},")
    return lines


def _variant(variant: Variant, indent: str) -> list[str]:
    """One arm of a union, as a Rust variant."""
    lines = doc_lines(variant.doc, indent)
    lines.append(f'{indent}#[serde(rename = "{variant.tag}")]')
    name = pascal(variant.tag)
    if variant.unit:
        lines.append(f"{indent}{name},")
        return lines
    if variant.payload is not None:
        lines.append(f"{indent}{name}({type_name(variant.payload)}),")
        return lines
    lines.append(f"{indent}{name} {{")
    for entry in variant.fields:
        lines.extend(_field(entry, f"{indent}    ", public=False))
    lines.append(f"{indent}}},")
    return lines


def _declaration(declaration: Declaration) -> list[str]:
    """One named type of the contracts, as Rust declares it."""
    lines = doc_lines(declaration.doc)
    match declaration:
        case Alias(name, target, _, constrained):
            if constrained and type_name(target) != "String":
                # A bound the alias neither holds nor checks; the declaring
                # type's own suppressions say where it is checked instead.
                lines.append(BOUNDED_NUMBER_DIRECTIVE)
            elif constrained:
                # The schema constrains the scalar, and an alias of it does
                # not: the generator has no validated scalar type yet.
                lines.append(ALIAS_DIRECTIVE)
            lines.append(f"pub type {name} = {type_name(target)};")
        case Enumeration(name, _, values):
            lines.append("#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]")
            lines.append(f"pub enum {name} {{")
            for value, said in values:
                lines.extend(doc_lines(said, "    "))
                lines.append(f'    #[serde(rename = "{value}")]')
                lines.append(f"    {pascal(value)},")
            lines.append("}")
        case Struct(name, _, fields, variants, tag_field) if tag_field:
            lines.append(DERIVES)
            lines.append(f"pub struct {name} {{")
            for entry in fields:
                lines.extend(_field(entry, "    "))
            lines.extend(
                doc_lines(
                    f"Which arm this is, and what that arm carries. It travels "
                    f"flattened into this object, under `{tag_field}`.",
                    "    ",
                )
            )
            lines.append("    #[serde(flatten)]")
            lines.append(f"    pub {rust_identifier(tag_field)}: {name}{pascal(tag_field)},")
            lines.append("}")
            lines.append("")
            lines.extend(doc_lines(f"Which arm one `{name}` is, and what that arm carries."))
            lines.append(DERIVES)
            lines.append(f'#[serde(tag = "{tag_field}")]')
            lines.append(f"pub enum {name}{pascal(tag_field)} {{")
            for variant in variants:
                lines.extend(_variant(variant, "    "))
            lines.append("}")
        case Struct(name, _, fields, _, _) if any(entry.paired_with for entry in fields):
            lines.extend(_paired_struct(name, fields))
        case Struct(name, _, fields, _, _, fixed_flat):
            lines.append(DERIVES)
            if fixed_flat:
                # The contract fixes these fields flat; the declaring type's
                # own suppression names what holds them together.
                lines.append(FIXED_FLAT_DIRECTIVE)
            lines.append(f"pub struct {name} {{")
            for entry in fields:
                lines.extend(_field(entry, "    "))
            lines.append("}")
        case Union(name, _, variants, tag_field):
            lines.append(DERIVES)
            if tag_field:
                lines.append(f'#[serde(tag = "{tag_field}")]')
            lines.append(f"pub enum {name} {{")
            for variant in variants:
                lines.extend(_variant(variant, "    "))
            lines.append("}")
        case _:  # pragma: no cover - the model declares no fifth kind
            msg = f"{declaration!r} is not a declaration Rust is generated for"
            raise TypeError(msg)
    return lines


def _paired_struct(name: str, fields: tuple[Field, ...]) -> list[str]:
    """An object one of whose booleans is held in step with an optional sibling.

    The marker means one thing: the boolean is false exactly when the sibling
    it names is sent. The object is read through its own form as sent, and a
    document in which the two disagree is refused as it is read rather than
    handed on as a value no server sends.

    Raises:
        ValueError: If a marked field is not a boolean, or names a sibling
            that is not an optional field of the same object.
    """
    by_name = {entry.name: entry for entry in fields}
    pairs: list[tuple[str, str]] = []
    for entry in fields:
        if not entry.paired_with:
            continue
        partner = by_name.get(entry.paired_with)
        if entry.type != Scalar("boolean") or partner is None or partner.required:
            msg = f"`{name}.{entry.name}` is paired with no optional sibling it could be held to"
            raise ValueError(msg)
        pairs.append((entry.name, partner.name))
    sent = f"{name}AsSent"
    lines = [DERIVES, f'#[serde(try_from = "{sent}")]', f"pub struct {name} {{"]
    for entry in fields:
        lines.extend(_field(entry, "    "))
    lines += [
        "}",
        "",
        *doc_lines(
            f"One `{name}` as it was sent, before its paired fields are held to each other."
        ),
        "#[derive(Deserialize)]",
        f"struct {sent} {{",
    ]
    partners = {partner for _, partner in pairs}
    for entry in fields:
        if entry.name not in partners:
            lines.extend(_field(entry, "    ", public=False))
            continue
        # Read as sent, so a null sent for it is told apart from its absence,
        # and refused.
        lines += [
            *doc_lines(entry.doc, "    "),
            "    #[serde(default)]",
            f"    {rust_identifier(entry.name)}: {SENT}<{type_name(entry.type)}>,",
        ]
    lines += [
        "}",
        "",
        f"impl TryFrom<{sent}> for {name} {{",
        "    type Error = String;",
        "",
        f"    fn try_from(sent: {sent}) -> Result<Self, Self::Error> {{",
    ]
    for flag, partner in pairs:
        flag_name, partner_name = rust_identifier(flag), rust_identifier(partner)
        lines += [
            f"        let {partner_name} = match sent.{partner_name} {{",
            f"            {SENT}::Absent => None,",
            f"            {SENT}::Value(value) => Some(value),",
            f"            {SENT}::Null => {{",
            "                return Err(",
            f'                    "`{partner}` is sent as one or not at all, never as null"',
            "                        .to_owned(),",
            "                );",
            "            }",
            "        };",
            f"        if sent.{flag_name} == {partner_name}.is_some() {{",
            "            return Err(",
            f'                "`{flag}` is false exactly when `{partner}` is sent, '
            'and they disagree"',
            "                    .to_owned(),",
            "            );",
            "        }",
        ]
    lines += [
        "        Ok(Self {",
        *(
            f"            {rust_identifier(entry.name)},"
            if entry.name in partners
            else f"            {rust_identifier(entry.name)}: sent.{rust_identifier(entry.name)},"
            for entry in fields
        ),
        "        })",
        "    }",
        "}",
    ]
    return lines


def _argument(parameter: Parameter) -> str:
    """One value a generated method takes, as Rust declares it."""
    spelled = rust_identifier(parameter.name)
    if parameter.optional:
        return f"{spelled}: Option<{type_name(parameter.carried)}>"
    match parameter.carried:
        case Scalar("string"):
            return f"{spelled}: &str"
        case Scalar(kind):
            return f"{spelled}: {SCALARS[kind]}"
        case Ref(name):
            return f"{spelled}: &{name}"
    msg = f"{parameter!r} is not a value a Rust method takes"
    raise TypeError(msg)


#: The most arguments `clippy::too_many_arguments` admits, the receiver
#: included.
CLIPPY_ARGUMENT_LIMIT = 7

#: Why a generated method past that limit takes its arguments one by one, as
#: the comment above its directive says at its own site.
TOO_MANY_REASON = (
    "One argument per value the operation declares, as every client takes them; "
    "suppressions.toml has the reason."
)


def _is_text(shape: TypeExpr, texts: frozenset[str]) -> bool:
    """Whether a value is already the text it travels as: a string, or an alias of one."""
    return shape == Scalar("string") or (isinstance(shape, Ref) and shape.name in texts)


def _query_owned(parameter: Parameter, texts: frozenset[str]) -> str:
    """One required query value, as the owned text a request carries it as."""
    spelled = rust_identifier(parameter.name)
    if _is_text(parameter.carried, texts):
        return f"{spelled}.to_owned()"
    return f"{spelled}.to_string()"


def _target(operation: Operation) -> str:
    """The request target one call is made to, as Rust builds it."""
    path = operation.path
    for parameter in operation.parameters:
        if parameter.located == "path":
            path = path.replace(f"{{{parameter.name}}}", f"{{{rust_identifier(parameter.name)}}}")
    return path


def _method(operation: Operation, texts: frozenset[str]) -> list[str]:
    """One operation, as the Rust client's own method."""
    supplied = operation.supplied()
    # A two-valued argument carries its field's directive on the line above
    # it, which rustfmt keeps where it is written; so does a flag an operation's
    # own body declares and requires, both of whose values are requests.
    arguments = ", ".join(
        [
            "&self",
            *(
                f"\n        {TWO_VALUED_DIRECTIVE}\n        {_argument(parameter)}"
                if parameter.two_valued_fact or _argument(parameter).endswith(": bool")
                else _argument(parameter)
                for parameter in supplied
            ),
        ]
    )
    lines = doc_lines(
        f"Call `{operation.name}` on the configured supervisor.\n\n"
        f"# Errors\n\n"
        f"Returns `ClientError` when the supervisor could not be reached, when "
        f"it answered something this client cannot read"
        + (
            ", when this client refuses the call before making it because the "
            "reason is empty, and when the policy refused the action — which "
            "arrives as `ClientError::Rejected`, carrying the reason, the value "
            "asked for and the range allowed."
            if operation.mutating
            else "."
        ),
        "    ",
    )
    if operation.name in NAMED_FOR_WHAT_IS_ASKED:
        lines.append(f"    // {NAME_DIRECTIVE}")
    if len(supplied) + 1 > CLIPPY_ARGUMENT_LIMIT:
        # A method takes the values its operation declares, one argument
        # each, so one whose contract variant has more fields than the lint
        # admits says so at its own site; `suppressions.toml` has the reason.
        lines.append(f"    // {TOO_MANY_REASON}")
        lines.append("    #[expect(clippy::too_many_arguments)]")
    lines.append(
        f"    pub fn {method_name(operation.name, 'rust')}({arguments}) "
        f"-> Result<{operation.answer}, ClientError> {{"
    )
    if operation.mutating:
        lines.append("        crate::reason_given(reason)?;")
    target = _target(operation)
    # A path that takes no value — the prints listing — is a plain string: a
    # `format!` with nothing to format is a finding of the client's own linter.
    built = f'format!("{target}")' if "{" in target else f'String::from("{target}")'
    lines.append(f"        let target = {built};")

    query = [parameter for parameter in supplied if parameter.located == "query"]
    required = [parameter for parameter in query if not parameter.optional]
    if query:
        # The values every call carries are the list's own start; the rest
        # are pushed onto it when they are given.
        start = ", ".join(
            f'("{parameter.name}".to_owned(), {_query_owned(parameter, texts)})'
            for parameter in required
        )
        mutable = "mut " if len(required) < len(query) else ""
        initial = f"vec![{start}]" if required else "Vec::new()"
        lines.append(f"        let {mutable}asked: Vec<(String, String)> = {initial};")
        for parameter in query:
            spelled = rust_identifier(parameter.name)
            carried = parameter.carried
            item = carried.item if isinstance(carried, ListOf) else carried
            if not parameter.optional:
                continue
            if parameter.repeated:
                # A value the description says is repeated travels once per item.
                lines.append(f"        for value in {spelled}.into_iter().flatten() {{")
            else:
                lines.append(f"        if let Some(value) = {spelled} {{")
            # A string, or an alias of one, is already the text it travels as.
            text = "value" if _is_text(item, texts) else "value.to_string()"
            lines.append(f'            asked.push(("{parameter.name}".to_owned(), {text}));')
            lines.append("        }")
    else:
        lines.append("        let asked: Vec<(String, String)> = Vec::new();")

    body = [parameter for parameter in operation.parameters if parameter.located == "body"]
    if body:
        lines.append("        let mut sending = serde_json::Map::new();")
        for parameter in body:
            spelled = rust_identifier(parameter.name)
            if parameter.name == ACTOR_PARAMETER:
                given = "self.actor()"
            elif parameter.optional:
                lines.append(f"        if let Some(value) = {spelled} {{")
                lines.append(
                    f'            sending.insert("{parameter.name}".to_owned(), '
                    f"crate::as_value(&value)?);"
                )
                lines.append("        }")
                continue
            else:
                given = spelled
            lines.append(
                f'        sending.insert("{parameter.name}".to_owned(), '
                f"crate::as_value(&{given})?);"
            )
        lines.append("        let sending = Some(serde_json::Value::Object(sending));")
    else:
        lines.append("        let sending: Option<serde_json::Value> = None;")

    lines.append(f'        self.call("{operation.method}", &target, &asked, sending.as_ref())')
    lines.append("    }")
    return lines


def _kind_table(contract: Contract) -> list[str]:
    """The table from kind name to payload type, and the accessor that reads it.

    One trait implemented per payload type the server declares, and one method
    on the envelope reading a payload out as that type — for a matching kind —
    and answering nothing for any other, a kind a newer server writes included.
    """
    if not contract.event_kinds:
        return []
    lines = doc_lines(
        "One payload type declared under a kind name, by the domain that owns it.\n\n"
        "The table from kind name to payload type, as the server declares it: "
        "every kind below has exactly one implementation here, and a kind this "
        f"client does not know flows through `{ENVELOPE}` untouched."
    )
    lines += [
        "pub trait EventPayloadKind: serde::de::DeserializeOwned {",
        "    /// The name this payload's events are written down under.",
        "    const KIND: &'static str;",
        "}",
        "",
    ]
    for kind in contract.event_kinds:
        lines += [
            f"impl EventPayloadKind for {kind.payload} {{",
            f'    const KIND: &\'static str = "{kind.name}";',
            "}",
            "",
        ]
    lines += doc_lines("Every kind the server declares a payload type for, in name order.")
    lines += [
        f"pub const EVENT_KINDS: [&str; {len(contract.event_kinds)}] = [",
        *(f'    "{kind.name}",' for kind in contract.event_kinds),
        "];",
        "",
        f"impl {ENVELOPE} {{",
        *doc_lines(
            "The payload as `P`, when this event is under the kind `P` declares.\n\n"
            "Answers `None` for an event of any other kind — one this client knows "
            "or one it does not — and the parse failure for an event under the "
            "right kind whose payload is not of the type.",
            "    ",
        ),
        "    #[must_use]",
        "    pub fn payload_as<P: EventPayloadKind>(&self) -> "
        "Option<Result<P, serde_json::Error>> {",
        f"        (self.{rust_identifier(KIND_FIELD)} == P::KIND)",
        f"            .then(|| serde_json::from_value("
        f"self.{rust_identifier(PAYLOAD_FIELD)}.clone()))",
        "    }",
        "}",
        "",
    ]
    return lines


def emit(contract: Contract) -> str:
    """The whole generated module of the Rust client."""
    # The aliases of a bare string, which a request carries as they are.
    texts = frozenset(
        declaration.name
        for declaration in contract.declarations
        if isinstance(declaration, Alias) and declaration.target == Scalar("string")
    )
    lines = [
        line.rstrip()
        for line in banner("//!", "the Rust client's request and response types").split("\n")
    ]
    lines += [
        "",
        "use std::collections::BTreeMap;",
        "",
        "use serde::{Deserialize, Serialize};",
        "",
        "use crate::{Client, ClientError};",
        "",
        *doc_lines(
            "The version of the server contract these types were generated from: the "
            "version of the workspace this crate is compiled from. A published crate "
            "reports the release version it was built at, and a crate compiled from a "
            "checkout reports that checkout's workspace version."
        ),
        'pub const CONTRACT_VERSION: &str = env!("CARGO_PKG_VERSION");',
        "",
        *doc_lines(
            "Every operation this client exposes a method for, which is every operation "
            "the server declares and no other."
        ),
        f"pub const OPERATION_NAMES: [&str; {len(contract.operations)}] = [",
        *(f'    "{operation.name}",' for operation in contract.operations),
        "];",
        "",
    ]
    if _sends_null(contract):
        lines.extend(_present())
    if any(
        entry.paired_with
        for declaration in contract.declarations
        for entry in _declared_fields(declaration)
    ):
        lines.extend(_sent())
    for declaration in contract.declarations:
        lines.extend(_declaration(declaration))
        lines.append("")

    lines.extend(_kind_table(contract))

    lines.append("impl Client {")
    for operation in contract.operations:
        lines.extend(_method(operation, texts))
        lines.append("")
    lines.append("}")
    return "\n".join(lines) + "\n"


__all__ = ["ACTOR_PARAMETER", "REASON_PARAMETER", "emit", "type_name"]


def _rust_argument(parameter: Parameter, value: object, contract: Contract) -> str:
    """One value the walk calls a Rust method with, as Rust writes it."""
    from contract_codegen.walk import document

    shape = parameter.carried
    match shape:
        case Scalar("string"):
            given = f'"{value}"'
        case Scalar("number") | Scalar("integer") | Scalar("boolean"):
            given = str(value).lower() if isinstance(value, bool) else str(value)
        case Ref(name):
            given = f'&parsed::<{name}>(r#"{document(value)}"#)'
        case ListOf(Scalar("string")) if isinstance(value, list):
            listed = ", ".join(f'"{item}".to_owned()' for item in value)
            given = f"vec![{listed}]"
        case _:
            msg = f"{parameter!r} is not a value a Rust walk can supply"
            raise TypeError(msg)
    if not parameter.optional:
        return given
    if isinstance(shape, Ref):
        return f"Some({given.removeprefix('&')})"
    if shape == Scalar("string"):
        return f"Some({given}.to_owned())"
    return f"Some({given})"


def emit_walk(contract: Contract) -> str:
    """The whole generated walk of the Rust client."""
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
        | {"Actor", "Client", "ClientError", "RejectionReason"}
        | (
            {"RecoveryRejection"}
            if any(
                is_recovery_refusal(step.rejection)
                for step in plan(contract)
                if step.rejection is not None
            )
            else set()
        )
        | ({"EVENT_KINDS", events.known_type} if events else set())
    )
    lines = [
        line.rstrip()
        for line in banner(
            "//!", "the Rust client's walk over every operation the server declares"
        ).split("\n")
    ]
    lines += ["//!"]
    lines += [
        f"//!{f' {line}' if line else ''}"
        for line in wrapped(
            "Every method this client exposes is driven here against a stub host on a "
            "real socket: what the host received is asserted against what the operation "
            "declares, and what the method answered is asserted to carry, field for "
            "field, exactly the document the host sent. A client that transformed a "
            "value on the way out fails that equality rather than needing a probe that "
            "guesses how it transformed it."
        )
    ]
    lines += [
        "",
        '#[path = "support/host.rs"]',
        "mod host;",
        "",
        "use host::Host;",
        "use printobserver_sdk::{" + ", ".join(named) + "};",
        "use serde::de::DeserializeOwned;",
        "use serde_json::Value;",
        "",
        "/// One document of the contracts, as the type it is a document of.",
        "///",
        "/// # Panics",
        "///",
        "/// Panics when the document is not one of that type, which is a walk and a",
        "/// client generated from two different descriptions.",
        "fn parsed<T: DeserializeOwned>(document: &str) -> T {",
        '    serde_json::from_str(document).expect("a generated document is of its own type")',
        "}",
        "",
        "/// The actor every client of this walk acts as.",
        "fn actor() -> Actor {",
        f'    parsed::<Actor>(r#"{actor(contract)}"#)',
        "}",
        "",
    ]

    for step in plan(contract):
        call = ", ".join(
            _rust_argument(parameter, value, contract) for parameter, value in step.arguments
        )
        lines += [
            f"/// `{step.name}` sends what it declares and answers what the server sent.",
            "#[test]",
            f"fn {step.name}_sends_what_it_declares_and_answers_what_the_server_sent() {{",
            f'    let answer: Value = serde_json::from_str(r#"{document(step.answer)}"#)',
            '        .expect("a generated answer is a document");',
            "    let host = Host::answering(200, &answer.to_string());",
            "    let client = Client::new(host.address(), actor());",
            "",
            f"    let answered = client.{method_name(step.name, 'rust')}({call})",
            f'        .expect("`{step.name}` is answered");',
            "",
            "    let received = host.received();",
            f'    assert_eq!(received.method, "{step.method}");',
            f'    assert_eq!(received.target, "{step.target}");',
        ]
        if step.body is None:
            lines.append('    assert_eq!(received.body, "");')
        else:
            lines += [
                f'    let sent: Value = serde_json::from_str(r#"{document(step.body)}"#)',
                '        .expect("a generated body is a document");',
                "    assert_eq!(",
                '        serde_json::from_str::<Value>(&received.body).expect("a body"),',
                "        sent,",
                '        "this call sent something other than what its operation declares"',
                "    );",
            ]
        lines += [
            "    assert_eq!(",
            '        serde_json::to_value(&answered).expect("an answer is a document"),',
            "        answer,",
            '        "this call answered something other than what the server sent"',
            "    );",
            "}",
            "",
        ]

        if step.rejection is not None:
            lines += [
                f"/// `{step.name}` surfaces the policy's own refusal, typed.",
                "#[test]",
                f"fn {step.name}_surfaces_the_policys_own_refusal() {{",
                f'    let refusal: Value = serde_json::from_str(r#"{document(step.rejection)}"#)',
                '        .expect("a generated refusal is a document");',
                "    let host = Host::answering(409, &refusal.to_string());",
                "    let client = Client::new(host.address(), actor());",
                "",
                f"    let refused = client.{method_name(step.name, 'rust')}({call})",
                f'        .expect_err("`{step.name}` is refused");',
                "",
                *(
                    [
                        "    let ClientError::RecoveryRejected(rejection) = refused else {",
                        '        panic!("the recovery\'s refusal did not arrive as one");',
                        "    };",
                        "    assert_eq!(rejection.requested, Some(1.5));",
                        "    assert_eq!(",
                        ALLOWED_RANGE,
                        "        Some((0.5, 1.25))",
                        "    );",
                        "    assert!(matches!(rejection.rejection, "
                        "RecoveryRejection::OutOfBounds { .. }));",
                    ]
                    if is_recovery_refusal(step.rejection)
                    else [
                        "    let ClientError::Rejected(rejection) = refused else {",
                        '        panic!("the policy\'s refusal did not arrive as one");',
                        "    };",
                        *(
                            [
                                "    assert_eq!(rejection.requested, None);",
                                "    assert_eq!(rejection.allowed, None);",
                                "    assert!(matches!(rejection.reason, "
                                "RejectionReason::SpoolRefused { .. }));",
                            ]
                            if is_ledger_refusal(step.rejection)
                            else [
                                "    assert_eq!(rejection.requested, None);",
                                "    assert_eq!(rejection.allowed, None);",
                                "    assert!(matches!(rejection.reason, "
                                "RejectionReason::ActorMayNotRequest { .. }));",
                            ]
                            if is_hold_refusal(step.rejection)
                            else [
                                "    assert_eq!(rejection.requested, Some(1.5));",
                                "    assert_eq!(",
                                ALLOWED_RANGE,
                                "        Some((0.5, 1.25))",
                                "    );",
                                "    assert!(matches!(rejection.reason, "
                                "RejectionReason::OutOfBounds { .. }));",
                            ]
                        ),
                    ]
                ),
                "    assert_eq!(",
                '        serde_json::to_value(&rejection.answer).expect("an answer renders"),',
                "        refusal",
                "    );",
                "}",
                "",
            ]

        if step.operation.mutating:
            blank = ", ".join(
                '"   "'
                if parameter.name == REASON_NAME
                else _rust_argument(parameter, value, contract)
                for parameter, value in step.arguments
            )
            lines += [
                f"/// `{step.name}` makes no request at all when the reason is empty.",
                "#[test]",
                f"fn {step.name}_makes_no_request_when_the_reason_is_empty() {{",
                '    let host = Host::answering(200, "{}");',
                "    let client = Client::new(host.address(), actor());",
                "",
                f"    let refused = client.{method_name(step.name, 'rust')}({blank})",
                '        .expect_err("a call with no reason is refused");',
                "",
                "    assert!(matches!(refused, ClientError::NoReason));",
                '    assert_eq!(host.requests(), 0, "this call reached the server");',
                "}",
                "",
            ]
    if events is not None:
        lines.extend(_rust_event_walk(events, contract))
    return "\n".join(lines) + "\n"


def _rust_event_walk(events: EventStep, contract: Contract) -> list[str]:
    """The walk over the kind table: a known kind reads, an unknown one flows through."""
    from contract_codegen.walk import document

    call = ", ".join(
        _rust_argument(parameter, value, contract) for parameter, value in events.step.arguments
    )
    spelled = method_name(events.step.name, "rust")
    return [
        f"/// `{events.step.name}` carries every event through, and the kind table reads a",
        "/// known kind's payload as its type and answers nothing for a kind no client knows.",
        "#[test]",
        f"fn {events.step.name}_carries_a_known_and_an_unknown_kind_through_the_kind_table() {{",
        f'    let answer: Value = serde_json::from_str(r#"{document(events.answer)}"#)',
        '        .expect("a generated answer is a document");',
        "    let host = Host::answering(200, &answer.to_string());",
        "    let client = Client::new(host.address(), actor());",
        "",
        f"    let answered = client.{spelled}({call})",
        f'        .expect("`{events.step.name}` is answered");',
        "",
        "    assert_eq!(",
        '        serde_json::to_value(&answered).expect("an answer is a document"),',
        "        answer,",
        '        "an event under a kind this client knows, or one it does not, \\',
        '         was changed on the way through"',
        "    );",
        f"    let [known, unknown] = answered.{rust_identifier(events.field)}.as_slice() else {{",
        '        panic!("the answer carried something other than the two events served");',
        "    };",
        f'    assert_eq!(known.{rust_identifier(KIND_FIELD)}, "{events.known_kind}");',
        f"    let read: {events.known_type} = known",
        f"        .payload_as::<{events.known_type}>()",
        '        .expect("a known kind reads through the table")',
        '        .expect("the payload is of its own type");',
        "    assert_eq!(",
        '        serde_json::to_value(&read).expect("a payload is a document"),',
        f'        serde_json::from_str::<Value>(r#"{document(events.known["payload"])}"#)',
        '            .expect("a generated payload is a document")',
        "    );",
        f'    assert_eq!(unknown.{rust_identifier(KIND_FIELD)}, "{events.unknown["kind"]}");',
        f"    assert!(unknown.payload_as::<{events.known_type}>().is_none());",
        "    assert_eq!(",
        f"        unknown.{rust_identifier(PAYLOAD_FIELD)},",
        f'        serde_json::from_str::<Value>(r#"{document(events.unknown["payload"])}"#)',
        '            .expect("a generated payload is a document"),',
        '        "the opaque payload of a kind this client does not know was not carried through"',
        "    );",
        f'    assert!(EVENT_KINDS.contains(&"{events.known_kind}"));',
        f'    assert!(!EVENT_KINDS.contains(&"{events.unknown["kind"]}"));',
        "}",
        "",
    ]


#: How each token the real-supervisor walk supplies a value with is written in
#: Rust. Anything not here is written out as it stands, which is what a literal
#: number or a quoted string is.
LIVE_TOKENS = {
    "world.print_id": "&world.print_id",
    "world.image_id": "&world.image_id",
    "world.event_id": "&world.event_id",
    "world.file_name": "&world.file_name",
    # Already a reference where a step takes one, so nothing adds another.
    "manifest": "manifest",
    "reason": "REASON",
    "disposition:continue": "&printobserver_sdk::AcknowledgementDisposition::Continue",
    "outcome:interrupted": "&printobserver_sdk::PrintOutcome::Interrupted",
    "bool:false": "false",
    "bool:true": "true",
    "world.spool_id": "&world.spool_id",
    "world.read_at": "&world.read_at",
}

#: The same tokens as the value a body field must have carried, where that is
#: written differently from the argument — a `to_value` takes the value rather
#: than a reference to it.
LIVE_SENT = {
    "disposition:continue": "printobserver_sdk::AcknowledgementDisposition::Continue",
    "outcome:interrupted": "printobserver_sdk::PrintOutcome::Interrupted",
}


def _live_argument(parameter: Parameter, token: str) -> str:
    """One value the real walk calls a Rust method with.

    Every token below is written out as the expression Rust wants, references
    and all: a reference added here would be one the compiler immediately
    takes off again, which is a lint of its own.
    """
    from contract_codegen.walk import Absent, FromWorld, Kinds, Text, parsed

    match parsed(token):
        case Absent():
            return "None"
        case Text(text) if parameter.optional:
            return f"Some({json.dumps(text)}.to_owned())"
        case Text(text) if isinstance(parameter.carried, Ref):
            # A required value of a named text type is taken as a reference
            # to that type, an owned string, rather than as text.
            return f"&{json.dumps(text)}.to_owned()"
        case Text(text):
            return json.dumps(text)
        case Kinds(kinds):
            listed = ", ".join(f"{json.dumps(kind)}.to_owned()" for kind in kinds)
            return f"Some(vec![{listed}])" if parameter.optional else f"vec![{listed}]"
        case FromWorld(attribute) if parameter.optional:
            return f"Some(world.{attribute}.clone())"
        case _:
            pass
    if parameter.optional:
        return f"Some({LIVE_TOKENS.get(token, token)})"
    written = LIVE_TOKENS.get(token, token)
    if token not in LIVE_TOKENS and isinstance(parameter.carried, Ref):
        return f"&{written}"
    return written


def emit_live(contract: Contract) -> str:
    """The whole generated walk of the Rust client, against a real supervisor."""
    from contract_codegen.walk import REASON, plan_live, rejected_live

    lines = [
        line.rstrip()
        for line in banner(
            "//!", "the Rust client's walk over every operation, against a real supervisor"
        ).split("\n")
    ]
    lines += ["//!"]
    lines += [
        f"//!{f' {line}' if line else ''}"
        for line in wrapped(
            "Every method this client exposes is driven against the **real** "
            "printobserver supervisor — the program this repository builds, over the "
            "`OctoPrint` `just octoprint-up` started, holding a print and a stored image "
            "the supervisor's own ingress opened. A recording proxy sits in front of it, "
            "so what each assertion is against is the request that supervisor received "
            "and the answer it actually sent."
        )
    ]
    lines += ["//!"]
    lines += [
        f"//!{f' {line}' if line else ''}"
        for line in wrapped(
            "The order is the one a real machine admits: a printer is a state machine "
            "and the policy refuses an action that is not valid from where it is. It "
            "ends with the machine printing, where the bring-up left it."
        )
    ]
    lines += [
        "",
        '#[path = "support/live.rs"]',
        "mod live;",
        '#[path = "support/supervisor.rs"]',
        "mod supervisor;",
        "",
        "use std::collections::BTreeMap;",
        "",
        (
            "use printobserver_sdk::{Actor, Client, ClientError, JobManifest, RecoveryRejection, "
            "RejectionReason};"
            if any(step.operation.recovers for step in rejected_live(contract))
            else (
                "use printobserver_sdk::{Actor, Client, ClientError, JobManifest, RejectionReason};"
            )
        ),
        "",
        "/// The reason every mutating call of this walk carries.",
        f'const REASON: &str = "{REASON}";',
        "",
        "/// How long the machine is given to reach a state a step needs.",
        "const PATIENCE: std::time::Duration = std::time::Duration::from_secs(180);",
        "",
        "/// The manifest this walk writes and starts a print under.",
        "///",
        "/// It narrows nothing: what the walk needs is every adjustment the envelope",
        "/// allows to be answered, and a narrowing here would refuse one for a reason",
        "/// that is not what this walk is about.",
        "fn manifest(file_name: &str) -> JobManifest {",
        "    JobManifest {",
        "        camera_check: None,",
        "        file_name: file_name.to_owned(),",
        '        material: "PLA".to_owned(),',
        "        nozzle_diameter_mm: 0.4,",
        "        segment_spools: None,",
        '        slicer_profile: "the all-operation walk\'s own profile".to_owned(),',
        '        sheet: Some("smooth-pei".to_owned()),',
        "        allowed: BTreeMap::new(),",
        "        metadata: BTreeMap::new(),",
        "    }",
        "}",
        "",
        "/// Wait until the machine reports the state one step needs.",
        "///",
        "/// A real printer is a state machine and the policy refuses an action that is",
        "/// not valid from where it is, so a walk that went on regardless would assert",
        "/// against a machine that was somewhere else.",
        "///",
        "/// # Panics",
        "///",
        "/// Panics saying what it reported instead.",
        "fn ready(client: &Client, print_id: &str, wanted: &str) {",
        "    if wanted.is_empty() {",
        "        return;",
        "    }",
        "    let deadline = std::time::Instant::now() + PATIENCE;",
        '    let mut last = String::from("nothing was reported");',
        "    while std::time::Instant::now() < deadline {",
        '        let status = client.status(print_id).expect("a status read is answered");',
        "        if let Some(printer) = status.printer {",
        "            last = serde_json::to_string(&printer.connection).unwrap_or_default();",
        "            if last.trim_matches('\"') == wanted {",
        "                return;",
        "            }",
        "        }",
        "        std::thread::sleep(std::time::Duration::from_millis(500));",
        "    }",
        '    panic!("the machine reported {last} and the next step needs `{wanted}`");',
        "}",
        "",
        "/// Wait until tool 0 reads no more than 5 C below its target, as a person",
        "/// warms a nozzle before asking for a resume: a printer that holds no pause",
        "/// of its own does not warm it on resume, and a colder one is refused.",
        "///",
        "/// # Panics",
        "///",
        "/// Panics saying what it read instead.",
        "fn warmed(client: &Client, print_id: &str) {",
        "    let deadline = std::time::Instant::now() + PATIENCE;",
        '    let mut last = String::from("nothing was reported");',
        "    while std::time::Instant::now() < deadline {",
        '        let status = client.status(print_id).expect("a status read is answered");',
        "        let tool = status",
        "            .printer",
        "            .and_then(|printer| printer.tools.into_iter().next());",
        "        if let Some(tool) = tool {",
        "            let actual = tool.actual_c.map(|reported| reported.value);",
        "            let target = tool.target_c.map(|reported| reported.value);",
        "            if let (Some(actual), Some(target)) = (actual, target)",
        "                && actual >= target - 5.0",
        "            {",
        "                return;",
        "            }",
        '            last = format!("{actual:?} C against a target of {target:?} C");',
        "        }",
        "        std::thread::sleep(std::time::Duration::from_millis(500));",
        "    }",
        '    panic!("the nozzle read {last}, and a resume needs it warm");',
        "}",
        "",
    ]

    steps = plan_live(contract)
    for step in steps:
        call = ", ".join(_live_argument(parameter, token) for parameter, token in step.arguments)
        spelled = method_name(step.name, "rust")
        carried = _carries_manifest(step)
        if step.refused:
            lines += _live_refused_step(step, call, spelled, carried)
            continue
        if step.declined:
            lines += _live_declined_step(step, call, spelled, carried)
            continue
        lines += [
            f"/// `{step.name}`, answered by a real supervisor.",
            f"fn step_{step.name}(",
            "    client: &Client,",
            "    world: &supervisor::Supervisor,",
            "    proxy: &live::Proxy,",
            *(["    manifest: &printobserver_sdk::JobManifest,"] if carried else []),
            ") -> supervisor::Supervisor {" if step.follows else ") {",
            f'    ready(client, &world.print_id, "{step.state}");',
            *(["    warmed(client, &world.print_id);"] if step.warmed else []),
            "",
            f"    let answered = client.{spelled}({call})",
            f'        .expect("`{step.name}` is answered by a real supervisor");',
            "",
            "    let seen = proxy.last();",
            f'    assert_eq!(seen.method, "{step.method}", "`{step.name}`");',
            f'    assert_eq!(seen.target, {_live_target(step)}, "`{step.name}`");',
            f'    assert_eq!(seen.status, 200, "`{step.name}`");',
        ]
        lines.extend(_live_body_assertions(step))
        lines += [
            f'    live::same("{step.name}", &answered, &seen.answer);',
            *(
                [
                    "    supervisor::Supervisor {",
                    "        print_id: answered.record.print_id.clone(),",
                    "        ..world.clone()",
                    "    }",
                ]
                if step.follows
                else []
            ),
            "}",
            "",
        ]

    for step in rejected_live(contract):
        call = ", ".join(_live_argument(parameter, token) for parameter, token in step.arguments)
        spelled = method_name(step.name, "rust")
        carried = _carries_manifest(step)
        # A step whose call names nothing of the world still takes it, as every
        # refused step does, and says so in the name it binds it by.
        named = any(token.startswith("world.") for _, token in step.arguments)
        other_than_the_grant = (
            f'        "`{step.name}` was refused for something other than the grant: {{:?}}",'
        )
        lines += [
            f"/// `{step.name}`, refused by a real supervisor's own policy.",
            f"fn refused_{step.name}(",
            "    client: &Client,",
            f"    {'world' if named else '_world'}: &supervisor::Supervisor,",
            "    proxy: &live::Proxy,",
            *(["    manifest: &printobserver_sdk::JobManifest,"] if carried else []),
            ") {",
            f"    let refused = client.{spelled}({call})",
            f'        .expect_err("`{step.name}` is refused for an actor granted nothing");',
            "",
            *(
                [
                    "    let ClientError::RecoveryRejected(rejection) = refused else {",
                    f'        panic!("`{step.name}`: the refusal did not arrive as a rejection");',
                    "    };",
                    "    assert!(",
                    "        matches!(",
                    "            rejection.rejection,",
                    "            RecoveryRejection::ActorMayNotRequest { .. }",
                    "        ),",
                    other_than_the_grant,
                    "        rejection.rejection",
                    "    );",
                ]
                if step.operation.recovers
                else [
                    "    let ClientError::Rejected(rejection) = refused else {",
                    f'        panic!("`{step.name}`: the refusal did not arrive as a rejection");',
                    "    };",
                    "    assert!(",
                    "        matches!(rejection.reason, "
                    "RejectionReason::ActorMayNotRequest { .. }),",
                    other_than_the_grant,
                    "        rejection.reason",
                    "    );",
                ]
            ),
            "    let seen = proxy.last();",
            f'    assert_eq!(seen.status, 409, "`{step.name}`");',
            f'    live::same("{step.name}", &rejection.answer, &seen.answer);',
            "}",
            "",
        ]

    lines += [
        "/// The world, about the print the machine is running when it runs one.",
        "///",
        "/// The policy refuses an action against an ended print before it asks whether",
        "/// the actor may request it at all, so a refusal for the grant is asked of the",
        "/// print the machine is running rather than of one a read has ended.",
        "fn about_the_running_print(",
        "    client: &Client,",
        "    world: supervisor::Supervisor,",
        ") -> supervisor::Supervisor {",
        '    match client.prints().expect("a listing is answered").active {',
        "        Some(print_id) => supervisor::Supervisor { print_id, ..world },",
        "        None => world,",
        "    }",
        "}",
        "",
        "/// Every method, answered by a real supervisor, in the one order it admits.",
        "#[test]",
        "fn every_method_is_answered_by_a_real_supervisor() {",
        '    let root = tempfile::tempdir().expect("this walk\'s own root");',
        "    let mut standing = supervisor::standing(root.path(), false);",
        "    let world = standing.at.clone();",
        "    let proxy = live::Proxy::in_front_of(&world.server);",
        "    let client = Client::new(proxy.url(), Actor::Operator)",
        "        .with_credential(&*world.credential);",
        "    let manifest = manifest(&world.file_name);",
        "",
        *(
            f"    {'let world = ' if step.follows else ''}"
            f"step_{step.name}(&client, &world, &proxy{_live_handed(step)});"
            for step in steps
        ),
        "",
        f'    assert!(proxy.calls() >= {len(steps)}, "every call went through the proxy");',
        "    standing.stop();",
        "}",
        "",
        "/// Every action, refused by a real supervisor's own policy, as a typed rejection.",
        "///",
        "/// One client acting as the operator — the one identity its credential is —",
        "/// against a supervisor whose envelope grants the operator nothing, about the",
        "/// print its machine is running. The policy takes that decision before it",
        "/// looks at the state, the interval or the bounds, so every action is refused",
        "/// from wherever the machine happens to be, and nothing moves.",
        "#[test]",
        "fn every_action_is_refused_as_a_typed_rejection_by_a_real_supervisor() {",
        '    let root = tempfile::tempdir().expect("this walk\'s own root");',
        "    let mut standing = supervisor::standing(root.path(), true);",
        "    let world = standing.at.clone();",
        "    let proxy = live::Proxy::in_front_of(&world.server);",
        "    let client = Client::new(proxy.url(), Actor::Operator)",
        "        .with_credential(&*world.credential);",
        "    let manifest = manifest(&world.file_name);",
        "    let world = about_the_running_print(&client, world);",
        "",
        *(
            f"    refused_{step.name}(&client, &world, &proxy{_live_handed(step)});"
            for step in rejected_live(contract)
        ),
        "",
        "    standing.stop();",
        "}",
    ]
    return "\n".join(lines) + "\n"


def _live_refused_step(step: LiveStep, call: str, spelled: str, carried: bool) -> list[str]:
    """One step of the real walk the policy answers with its stated rejection."""
    variant = "".join(word.capitalize() for word in step.refused.split("_"))
    lines = [
        f"/// `{step.name}`, answered by a real supervisor's policy as `{step.refused}`.",
        f"fn step_{step.name}(",
        "    client: &Client,",
        "    world: &supervisor::Supervisor,",
        "    proxy: &live::Proxy,",
        *(["    manifest: &printobserver_sdk::JobManifest,"] if carried else []),
        ") {",
        f'    ready(client, &world.print_id, "{step.state}");',
        "",
        f"    let refused = client.{spelled}({call})",
        f'        .expect_err("`{step.name}` is refused from where the machine is");',
        "",
        "    let ClientError::Rejected(rejection) = refused else {",
        f'        panic!("`{step.name}`: the refusal did not arrive as a rejection");',
        "    };",
        "    assert!(",
        f"        matches!(rejection.reason, RejectionReason::{variant} {{ .. }}),",
        f'        "`{step.name}` was refused for something other than `{step.refused}`: {{:?}}",',
        "        rejection.reason",
        "    );",
        "    let seen = proxy.last();",
        f'    assert_eq!(seen.method, "{step.method}", "`{step.name}`");',
        f'    assert_eq!(seen.target, {_live_target(step)}, "`{step.name}`");',
        f'    assert_eq!(seen.status, 409, "`{step.name}`");',
    ]
    lines.extend(_live_body_assertions(step))
    lines += [
        f'    live::same("{step.name}", &rejection.answer, &seen.answer);',
        "}",
        "",
    ]
    return lines


def _live_declined_step(step: LiveStep, call: str, spelled: str, carried: bool) -> list[str]:
    """One step of the real walk the server declines in its own error shape."""
    said = json.dumps(step.declined)
    lines = [
        f"/// `{step.name}`, declined by a real supervisor for want of what it needs.",
        f"fn step_{step.name}(",
        "    client: &Client,",
        "    world: &supervisor::Supervisor,",
        "    proxy: &live::Proxy,",
        *(["    manifest: &printobserver_sdk::JobManifest,"] if carried else []),
        ") {",
        f'    ready(client, &world.print_id, "{step.state}");',
        "",
        f"    let declined = client.{spelled}({call})",
        f'        .expect_err("`{step.name}` is declined by this world\'s supervisor");',
        "",
        "    let ClientError::Refused { status, detail } = declined else {",
        f"        panic!(\"`{step.name}`: the refusal did not arrive in the server's own words: "
        '{declined:?}");',
        "    };",
        f'    assert_eq!(status, {DECLINED_STATUS}, "`{step.name}`");',
        f'    assert_eq!(detail, {said}, "`{step.name}`");',
        "    let seen = proxy.last();",
        f'    assert_eq!(seen.method, "{step.method}", "`{step.name}`");',
        f'    assert_eq!(seen.target, {_live_target(step)}, "`{step.name}`");',
        f'    assert_eq!(seen.status, {DECLINED_STATUS}, "`{step.name}`");',
        "    let answered: serde_json::Value =",
        '        serde_json::from_str(&seen.answer).expect("the supervisor answered a document");',
        f'    assert_eq!(answered["error"], {said}, "`{step.name}`");',
    ]
    lines.extend(_live_body_assertions(step))
    lines += ["}", ""]
    return lines


def _carries_manifest(step: LiveStep) -> bool:
    """Whether one step's own call takes the manifest the walk wrote."""
    return any(given == "manifest" for _, given in step.arguments)


def _live_handed(step: LiveStep) -> str:
    """What one step is handed beside the client, the world and the proxy."""
    return ", &manifest" if _carries_manifest(step) else ""


def _live_target(step: LiveStep) -> str:
    """The request target one real call must reach, as Rust builds it."""
    operation = step.operation
    path = operation.path
    for parameter in operation.parameters:
        if parameter.located == "path":
            path = path.replace(f"{{{parameter.name}}}", f"{{{parameter.name}}}")
    from contract_codegen.walk import live_query

    query = live_query(step)
    asked = [
        f"{one.name}={{{one.world}}}" if one.world else f"{one.name}={one.text}" for one in query
    ]
    whole = f"{path}?{'&'.join(asked)}" if asked else path
    bound = [parameter.name for parameter in operation.parameters if parameter.located == "path"]
    bound += [one.world for one in query if one.world and one.world not in bound]
    bindings = ", ".join(f"{name} = world.{name}" for name in bound)
    return f'format!("{whole}", {bindings})' if bindings else f'"{whole}"'


def _live_body_assertions(step: LiveStep) -> list[str]:
    """What the supervisor must have received in the body of one real call."""
    operation = step.operation
    body = [parameter for parameter in operation.parameters if parameter.located == "body"]
    if not body:
        return [f'    assert_eq!(seen.body, "", "`{operation.name}` sends no body");']
    supplied = {parameter.name: token for parameter, token in step.arguments}
    lines = [
        "    let sent: serde_json::Value = serde_json::from_str(&seen.body)",
        '        .expect("the supervisor received a document");',
        f'    assert_eq!(sent["actor"], serde_json::json!("operator"), "`{operation.name}`");'
        if any(parameter.name == "actor" for parameter in body)
        else "",
    ]
    for parameter in body:
        if parameter.name == "actor":
            continue
        token = supplied.get(parameter.name)
        if token is None or token == ABSENT:
            continue
        lines.append(
            f"    assert_eq!(\n"
            f'        sent["{parameter.name}"],\n'
            f"        serde_json::to_value({_live_sent(parameter, token)})"
            f'.expect("a value renders"),\n'
            f'        "`{operation.name}` sent another `{parameter.name}`"\n'
            f"    );"
        )
    return [line for line in lines if line]


def _live_sent(parameter: Parameter, token: str) -> str:
    """The value one body field must have carried, as Rust names it."""
    from contract_codegen.walk import live_text

    _ = parameter
    text = live_text(token)
    if text is not None:
        return json.dumps(text)
    return LIVE_SENT.get(token) or LIVE_TOKENS.get(token, token)
