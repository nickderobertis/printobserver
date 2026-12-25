"""The Node client's request and response types, and its one method per operation.

The types are interfaces and unions rather than classes, and that is what makes
the pass-through property true by construction: what a method answers **is**
the document the server sent, parsed and handed on, so there is nothing between
the two for a field to be transformed in.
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
    camel,
    method_name,
    pascal,
    typescript_member,
    typescript_property,
)
from contract_codegen.walk import ABSENT, DECLINED_STATUS, EventStep, LiveStep

#: What each scalar of the contracts is in TypeScript.
SCALARS = {
    "string": "string",
    "number": "number",
    "integer": "number",
    "boolean": "boolean",
    "null": "null",
}


def type_name(shape: TypeExpr) -> str:
    """One shape, as TypeScript spells it."""
    match shape:
        case Ref(name):
            return name
        case Scalar(kind):
            return SCALARS[kind]
        case ListOf(item):
            return f"Array<{type_name(item)}>"
        case MapOf(value):
            return f"Record<string, {type_name(value)}>"
        case Nullable(inner):
            return f"{type_name(inner)} | null"
        case AnyValue():
            return "unknown"
    msg = f"{shape!r} is not a shape TypeScript is generated for"
    raise TypeError(msg)


def doc_lines(text: str, indent: str = "") -> list[str]:
    """One description, as a documentation comment."""
    body = wrapped(text, indent)
    if len(body) == 1:
        return [f"{indent}/** {body[0]} */"]
    return [
        f"{indent}/**",
        *(f"{indent} *{f' {line}' if line else ''}" for line in body),
        f"{indent} */",
    ]


def _members(fields: tuple[Field, ...], indent: str) -> list[str]:
    """Every property of an object, as the body of an interface."""
    lines: list[str] = []
    for entry in fields:
        lines.extend(doc_lines(entry.doc, indent))
        optional = "" if entry.required else "?"
        spelled = typescript_property(entry.name)
        lines.append(f"{indent}{spelled}{optional}: {type_name(entry.type)};")
    return lines


def _inline(fields: tuple[Field, ...]) -> str:
    """One arm's own payload, as an object type written where it is used."""
    written = "; ".join(
        f"{typescript_property(entry.name)}{'' if entry.required else '?'}: {type_name(entry.type)}"
        for entry in fields
    )
    return "{ " + written + " }"


def _arm(union: str, variant: Variant, tag_field: str) -> str:
    """One arm of a union, as TypeScript spells it."""
    if tag_field:
        tagged = f'{typescript_property(tag_field)}: "{variant.tag}"; ' + "; ".join(
            f"{typescript_property(entry.name)}{'' if entry.required else '?'}: "
            f"{type_name(entry.type)}"
            for entry in variant.fields
        )
        return "{ " + tagged + " }"
    if variant.unit:
        return f'"{variant.tag}"'
    carried = type_name(variant.payload) if variant.payload is not None else _inline(variant.fields)
    return "{ " + f"{typescript_property(variant.tag)}: {carried}" + " }"


def _declaration(declaration: Declaration) -> list[str]:
    """One named type of the contracts, as TypeScript declares it."""
    match declaration:
        case Alias(name, target, doc):
            return [*doc_lines(doc), f"export type {name} = {type_name(target)};"]
        case Enumeration(name, doc, values):
            arms = " | ".join(f'"{value}"' for value, _ in values)
            return [*doc_lines(doc), f"export type {name} = {arms};"]
        case Struct(name, doc, fields, variants, tag_field) if tag_field:
            lines = [
                *doc_lines(f"What every arm of `{name}` carries beside its own payload.\n\n{doc}"),
                f"export interface {name}Common {{",
                *_members(fields, "  "),
                "}",
                "",
                *doc_lines(doc),
                f"export type {name} =",
            ]
            lines.extend(
                f"  | ({name}Common & {_arm(name, variant, tag_field)})" for variant in variants
            )
            lines[-1] += ";"
            return lines
        case Struct(name, doc, fields, _, _):
            return [
                *doc_lines(doc),
                f"export interface {name} {{",
                *_members(fields, "  "),
                "}",
            ]
        case Union(name, doc, variants, tag_field):
            lines = [*doc_lines(doc), f"export type {name} ="]
            lines.extend(f"  | {_arm(name, variant, tag_field)}" for variant in variants)
            lines[-1] += ";"
            return lines
        case _:  # pragma: no cover - the model declares no fifth kind
            msg = f"{declaration!r} is not a declaration TypeScript is generated for"
            raise TypeError(msg)


def _argument(parameter: Parameter) -> str:
    """One value a generated method takes, as TypeScript declares it."""
    if parameter.optional:
        return f"{camel(parameter.name)}?: {type_name(parameter.carried)}"
    return f"{camel(parameter.name)}: {type_name(parameter.type)}"


def _target(operation: Operation) -> str:
    """The request target one call is made to, as TypeScript builds it."""
    path = operation.path
    for parameter in operation.parameters:
        if parameter.located == "path":
            path = path.replace(f"{{{parameter.name}}}", f"${{{camel(parameter.name)}}}")
    return path


def _method(operation: Operation) -> list[str]:
    """One operation, as the Node client's own method."""
    supplied = operation.supplied()
    arguments = ", ".join(_argument(parameter) for parameter in supplied)
    said = (
        f"Call `{operation.name}` on the configured supervisor.\n\n"
        f"Rejects with `Unreachable` when nothing answered, with `Unreadable` "
        f"when the answer could not be read, and with `Refused` when the "
        f"supervisor said no"
    )
    if operation.mutating:
        said += (
            ". A call whose reason is empty is refused here, before a request is "
            "made, and the policy's own refusal arrives as `Rejected`, carrying "
            "the reason, the value asked for and the range allowed"
        )
    lines = doc_lines(f"{said}.", "  ")
    if operation.name in NAMED_FOR_WHAT_IS_ASKED:
        lines.append(f"  // {NAME_DIRECTIVE}")
    lines.append(
        f"  async {method_name(operation.name, 'typescript')}({arguments}): "
        f"Promise<{operation.answer}> {{"
    )
    if operation.mutating:
        lines.append("    reasonGiven(reason);")
    lines.append(f"    const target = `{_target(operation)}`;")

    query = [parameter for parameter in supplied if parameter.located == "query"]
    lines.append("    const asked: Array<[string, string]> = [];")
    for parameter in query:
        spelled = camel(parameter.name)
        lines.append(f"    if ({spelled} !== undefined) {{")
        if parameter.repeated:
            # A value the description says is repeated travels once per item.
            lines.append(f"      for (const value of {spelled}) {{")
            lines.append(f'        asked.push(["{parameter.name}", String(value)]);')
            lines.append("      }")
        else:
            lines.append(f'      asked.push(["{parameter.name}", String({spelled})]);')
        lines.append("    }")

    body = [parameter for parameter in operation.parameters if parameter.located == "body"]
    if body:
        lines.append("    const sending: Record<string, unknown> = {};")
        for parameter in body:
            spelled = camel(parameter.name)
            if parameter.name == ACTOR_PARAMETER:
                lines.append(f"    sending{typescript_member(parameter.name)} = this.actor;")
            elif parameter.optional:
                lines.append(f"    if ({spelled} !== undefined) {{")
                lines.append(f"      sending{typescript_member(parameter.name)} = {spelled};")
                lines.append("    }")
            else:
                lines.append(f"    sending{typescript_member(parameter.name)} = {spelled};")
    else:
        lines.append("    const sending = undefined;")
    lines.append(
        f'    return await this.call<{operation.answer}>("{operation.method}", '
        f'target, asked, sending, "{operation.answer}");'
    )
    lines.append("  }")
    return lines


def _kind_table(contract: Contract) -> list[str]:
    """The table from kind name to payload type, and the accessor that reads it.

    One interface keyed by kind literal, one constant listing the kinds, and
    one function answering an event's payload as the keyed type — for a
    matching kind — and `undefined` for any other, a kind a newer server writes
    included.
    """
    if not contract.event_kinds:
        return []
    lines = doc_lines(
        "Every kind the server declares a payload type for, keyed by the kind's "
        "name, and the type each payload has. A kind this client does not know "
        f"flows through `{ENVELOPE}` untouched, and is in no table."
    )
    lines += [
        "export interface EventPayloads {",
        *(f"  {typescript_property(kind.name)}: {kind.payload};" for kind in contract.event_kinds),
        "}",
        "",
        *doc_lines("Every kind the server declares a payload type for, in name order."),
        "export const EVENT_KINDS = [",
        *(f'  "{kind.name}",' for kind in contract.event_kinds),
        "] as const satisfies ReadonlyArray<keyof EventPayloads>;",
        "",
        *doc_lines(
            "The payload of one event as the type its kind declares, or `undefined` "
            "for an event of any other kind — one this client knows or one it does "
            "not. No validation beyond the kind's name: the payload is the document "
            "the server sent, handed on as the type the table says it is."
        ),
        "export function payloadOf<K extends keyof EventPayloads>(",
        f"  event: {ENVELOPE},",
        "  kind: K,",
        "): EventPayloads[K] | undefined {",
        f"  if (event{typescript_member(KIND_FIELD)} !== kind) {{",
        "    return undefined;",
        "  }",
        f"  return event{typescript_member(PAYLOAD_FIELD)} as EventPayloads[K];",
        "}",
        "",
    ]
    return lines


def _contract_version() -> list[str]:
    """`CONTRACT_VERSION`, read at import time from the workspace this module sits in.

    Nothing here states a version: a checkout reports its own workspace's, and
    the package a release publishes carries the release version as a literal
    stamped over everything between the two markers of its compiled module.
    """
    manifest = version.manifest_from(version.NODE_MODULE)
    return [
        f"// {version.BEGIN}",
        'import { readFileSync } from "node:fs";',
        'import { fileURLToPath } from "node:url";',
        'import { parse } from "smol-toml";',
        "",
        *doc_lines(
            "Found from this module's own location rather than the working directory, "
            "so a client imported from any checkout reads that checkout's version."
        ),
        f'const WORKSPACE_MANIFEST = fileURLToPath(new URL("{manifest}", import.meta.url));',
        "",
        *doc_lines("One key of a TOML table, or `undefined` where `table` is not a table."),
        "function entry(table: unknown, key: string): unknown {",
        '  return typeof table === "object" && table !== null && !Array.isArray(table)',
        "    ? (table as Record<string, unknown>)[key]",
        "    : undefined;",
        "}",
        "",
        *doc_lines(
            "The `[workspace.package]` version of the tree this module sits in, or an "
            "error naming the manifest when it cannot be read as TOML or declares none."
        ),
        "function workspaceVersion(): string {",
        "  let declared: unknown;",
        "  try {",
        '    declared = parse(readFileSync(WORKSPACE_MANIFEST, "utf8"));',
        "  } catch (error) {",
        "    throw new Error(",
        "      `@printobserver/sdk reads CONTRACT_VERSION from the workspace manifest "
        "${WORKSPACE_MANIFEST}, which could not be read: ${String(error)}`,",
        "    );",
        "  }",
        '  const found = entry(entry(entry(declared, "workspace"), "package"), "version");',
        f'  if (typeof found === "string" && /^{version.VERSION_PATTERN}$/.test(found)) {{',
        "    return found;",
        "  }",
        "  throw new Error(",
        "    `@printobserver/sdk reads CONTRACT_VERSION from the workspace manifest "
        "${WORKSPACE_MANIFEST}, which declares no [workspace.package] version a release "
        "could carry: ${JSON.stringify(found)}`,",
        "  );",
        "}",
        "",
        *doc_lines(
            "The version of the server contract these types were generated from. A "
            "published package reports the release version it was built at; used from "
            "a checkout, this module reports that checkout's workspace version, and "
            "refuses to import when it cannot read one."
        ),
        "export const CONTRACT_VERSION: string = workspaceVersion();",
        f"// {version.END}",
        "",
    ]


def _shape_table(contract: Contract) -> list[str]:
    """Every declaration, as the client checks a document against it.

    Written as the JSON it is, inside one template string parsed once on
    import, so the table is the generator's own text rather than a second
    rendering of it.
    """
    table = json.dumps(shape_table(contract), indent=1, sort_keys=True)
    return [
        *doc_lines(
            "Every declaration of the contracts, as the client checks a document against "
            "its declared type: generated from the same declarations as every type above."
        ),
        "export const SHAPES: Readonly<Record<string, unknown>> = JSON.parse(`",
        *table.splitlines(),
        "`);",
        "",
    ]


def emit(contract: Contract) -> str:
    """The whole generated module of the Node client."""
    lines = [
        "/**",
        *(
            f" *{f' {line}' if line else ''}"
            for line in banner("", "the Node client's request and response types").split("\n")
        ),
        " */",
        "",
        'import { GeneratedSurface, reasonGiven } from "./surface.ts";',
        "",
        *_contract_version(),
        "",
        *doc_lines(
            "Every operation this client exposes a method for, which is every operation "
            "the server declares and no other."
        ),
        "export const OPERATION_NAMES = [",
        *(f'  "{operation.name}",' for operation in contract.operations),
        "] as const;",
        "",
    ]
    for declaration in contract.declarations:
        lines.extend(_declaration(declaration))
        lines.append("")

    lines.extend(_kind_table(contract))
    lines.extend(_shape_table(contract))

    lines.extend(
        doc_lines(
            "One method per operation the server declares.\n\nEvery method here is "
            "generated from the checked-in description of the server's own "
            "operations. The transport, the configuration and the error vocabulary "
            "are hand-written, and this class is written against them."
        )
    )
    lines.append("export class GeneratedClient extends GeneratedSurface {")
    for operation in contract.operations:
        lines.extend(_method(operation))
        lines.append("")
    lines.append("}")
    return "\n".join(lines) + "\n"


__all__ = ["emit", "pascal", "type_name"]


def _typescript_argument(parameter: Parameter, value: object) -> str:
    """One value the walk calls a Node method with, as TypeScript writes it."""
    from contract_codegen.walk import document

    shape = parameter.carried
    match shape:
        case Scalar("string"):
            return f'"{value}"'
        case Scalar("boolean"):
            return str(value).lower()
        case Scalar("number") | Scalar("integer"):
            return str(value)
        case Ref(name):
            return f"JSON.parse('{document(value)}') as {name}"
        case ListOf(Scalar("string")):
            return json.dumps(value)
    msg = f"{parameter!r} is not a value a Node walk can supply"
    raise TypeError(msg)


def emit_walk(contract: Contract) -> str:
    """The whole generated walk of the Node client."""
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
    )
    lines = [
        "/**",
        *(
            f" *{f' {line}' if line else ''}"
            for line in banner(
                "", "the Node client's walk over every operation the server declares"
            ).split("\n")
        ),
        " *",
        *(
            f" *{f' {line}' if line else ''}"
            for line in wrapped(
                "Every method this client exposes is driven here against a stub host on "
                "a real socket: what the host received is asserted against what the "
                "operation declares, and what the method answered is asserted to carry, "
                "field for field, exactly the document the host sent. A client that "
                "transformed a value on the way out fails that equality rather than "
                "needing a probe that guesses how it transformed it."
            )
        ),
        " *",
        *(
            f" *{f' {line}' if line else ''}"
            for line in wrapped(
                "Every value of a named contract shape is the contract's own example "
                "document, parsed and asserted to be that shape with `as`: a parse "
                "answers an untyped value, and the assertion names the shape the example "
                "was drawn from rather than converting anything. What the host received "
                "is then compared with the example field for field, so an example that "
                "is not that shape fails there rather than being hidden by the assertion."
            )
        ),
        " */",
        "",
        'import { expect, test } from "bun:test";',
        'import { Client } from "../src/client.ts";',
        *(
            ['import { EVENT_KINDS, payloadOf } from "../src/contract.ts";']
            if events is not None
            else []
        ),
        f'import type {{ {", ".join(named)} }} from "../src/contract.ts";',
        'import { NoReason, Rejected } from "../src/surface.ts";',
        'import { Host } from "./host.ts";',
        "",
        "/** The actor every client of this walk acts as. */",
        f"const ACTOR = JSON.parse('{actor(contract)}') as Actor;",
        "",
    ]

    for step in plan(contract):
        call = ", ".join(
            _typescript_argument(parameter, value) for parameter, value in step.arguments
        )
        spelled = method_name(step.name, "typescript")
        lines += [
            f'test("{step.name} sends what it declares and answers what the server sent", '
            "async () => {",
            f"  const answer = JSON.parse('{document(step.answer)}');",
            "  await using host = Host.answering(200, answer);",
            "  const client = new Client({ server: host.address, actor: ACTOR });",
            "",
            f"  const answered = await client.{spelled}({call});",
            "",
            "  const received = host.received();",
            f'  expect(received.method).toBe("{step.method}");',
            f'  expect(received.target).toBe("{step.target}");',
        ]
        if step.body is None:
            lines.append('  expect(received.body).toBe("");')
        else:
            lines.append(
                f"  expect(JSON.parse(received.body)).toEqual(JSON.parse('{document(step.body)}'));"
            )
        lines += ["  expect(answered).toEqual(answer);", "});", ""]

        if step.rejection is not None:
            lines += [
                f'test("{step.name} surfaces the policy\'s own refusal", async () => {{',
                f"  const refusal = JSON.parse('{document(step.rejection)}');",
                "  await using host = Host.answering(409, refusal);",
                "  const client = new Client({ server: host.address, actor: ACTOR });",
                "",
                "  let refused: unknown;",
                "  try {",
                f"    await client.{spelled}({call});",
                "  } catch (raised) {",
                "    refused = raised;",
                "  }",
                "",
                "  expect(refused).toBeInstanceOf(Rejected);",
                "  if (!(refused instanceof Rejected)) {",
                f'    throw new Error("`{step.name}`: the refusal did not arrive as a rejection");',
                "  }",
                "  const rejection = refused;",
                *(
                    [
                        "  expect(rejection.requested).toBeUndefined();",
                        "  expect(rejection.allowed).toBeUndefined();",
                        '  expect(rejection.reason).toHaveProperty("spool_refused");',
                    ]
                    if is_ledger_refusal(step.rejection)
                    else [
                        "  expect(rejection.requested).toBeUndefined();",
                        "  expect(rejection.allowed).toBeUndefined();",
                        '  expect(rejection.reason).toHaveProperty("actor_may_not_request");',
                    ]
                    if is_hold_refusal(step.rejection)
                    else [
                        "  expect(rejection.requested).toBe(1.5);",
                        "  expect(rejection.allowed).toEqual({ min: 0.5, max: 1.25 });",
                        '  expect(rejection.reason).toHaveProperty("out_of_bounds");',
                    ]
                ),
                "  expect(rejection.answer).toEqual(refusal);",
                "});",
                "",
            ]

        if step.operation.mutating:
            lines += [
                f'test("{step.name} makes no request when the reason is empty", async () => {{',
            ]
            for blank in ('""', '"   "'):
                call_without = ", ".join(
                    blank
                    if parameter.name == REASON_NAME
                    else _typescript_argument(parameter, value)
                    for parameter, value in step.arguments
                )
                lines += [
                    "  {",
                    "    await using host = Host.answering(200, {});",
                    "    const client = new Client({ server: host.address, actor: ACTOR });",
                    "    let refused: unknown;",
                    "    try {",
                    f"      await client.{spelled}({call_without});",
                    "    } catch (raised) {",
                    "      refused = raised;",
                    "    }",
                    "    expect(refused).toBeInstanceOf(NoReason);",
                    "    expect(host.requests()).toBe(0);",
                    "  }",
                ]
            lines += ["});", ""]
    if events is not None:
        lines.extend(_typescript_event_walk(events))
    return "\n".join(lines).rstrip("\n") + "\n"


def _typescript_event_walk(events: EventStep) -> list[str]:
    """The walk over the kind table: a known kind reads, an unknown one flows through."""
    from contract_codegen.walk import document

    call = ", ".join(
        _typescript_argument(parameter, value) for parameter, value in events.step.arguments
    )
    spelled = method_name(events.step.name, "typescript")
    return [
        f'test("{events.step.name} carries a known and an unknown kind through the kind table", '
        "async () => {",
        f"  const answer = JSON.parse('{document(events.answer)}');",
        "  await using host = Host.answering(200, answer);",
        "  const client = new Client({ server: host.address, actor: ACTOR });",
        "",
        f"  const answered = await client.{spelled}({call});",
        "",
        "  expect(answered).toEqual(answer);",
        f"  const [known, unknown] = answered{typescript_member(events.field)};",
        "  if (known === undefined || unknown === undefined) {",
        '    throw new Error("the answer carried something other than the two events served");',
        "  }",
        f'  expect(known{typescript_member(KIND_FIELD)}).toBe("{events.known_kind}");',
        f'  const read = payloadOf(known, "{events.known_kind}");',
        f"  expect(read).toEqual(JSON.parse('{document(events.known['payload'])}'));",
        f'  expect(unknown{typescript_member(KIND_FIELD)}).toBe("{events.unknown["kind"]}");',
        f'  expect(payloadOf(unknown, "{events.known_kind}")).toBeUndefined();',
        f"  expect(unknown{typescript_member(PAYLOAD_FIELD)}).toEqual(",
        f"    JSON.parse('{document(events.unknown['payload'])}'),",
        "  );",
        f'  expect(EVENT_KINDS).toContain("{events.known_kind}");',
        f'  expect(EVENT_KINDS).not.toContain("{events.unknown["kind"]}");',
        "});",
        "",
    ]


#: How each token the real-supervisor walk supplies a value with is written in
#: TypeScript. Anything not here is written out as it stands.
LIVE_TOKENS = {
    "world.print_id": "world.print_id",
    "world.image_id": "world.image_id",
    "world.event_id": "world.event_id",
    "world.file_name": "world.file_name",
    "manifest": "manifest(world)",
    "reason": "REASON",
    "disposition:continue": '"continue"',
    "outcome:interrupted": '"interrupted"',
    "bool:false": "false",
    "bool:true": "true",
    "world.spool_id": "world.spool_id",
    "world.read_at": "world.read_at",
    "absent": "undefined",
}


def _live_argument(token: str) -> str:
    """One value the real walk calls a Node method with."""
    from contract_codegen.walk import live_kinds, live_text

    text = live_text(token)
    if text is not None:
        return json.dumps(text)
    kinds = live_kinds(token)
    if kinds is not None:
        return json.dumps(kinds)
    return LIVE_TOKENS.get(token, token)


def _live_target(step: LiveStep) -> str:
    """The request target one real call must reach, as TypeScript builds it."""
    from contract_codegen.walk import live_query

    path = step.operation.path
    for parameter in step.operation.parameters:
        if parameter.located == "path":
            path = path.replace(f"{{{parameter.name}}}", f"${{world.{parameter.name}}}")
    asked = [
        f"{one.name}=${{world.{one.world}}}" if one.world else f"{one.name}={one.text}"
        for one in live_query(step)
    ]
    whole = f"{path}?{'&'.join(asked)}" if asked else path
    return f"`{whole}`"


def _live_body(step: LiveStep) -> list[str]:
    """What the supervisor must have received in the body of one real call."""
    body = [parameter for parameter in step.operation.parameters if parameter.located == "body"]
    if not body:
        return ['  expect(seen.body).toBe("");']
    supplied = {parameter.name: given for parameter, given in step.arguments}
    lines = ["  const sent = JSON.parse(seen.body);"]
    for parameter in body:
        if parameter.name == "actor":
            lines.append('  expect(sent.actor).toBe("operator");')
            continue
        token = supplied.get(parameter.name)
        if token is None or token == ABSENT:
            continue
        lines.append(
            f"  expect(sent{typescript_member(parameter.name)}).toEqual({_live_argument(token)});"
        )
    return lines


def _live_refused_step(step: LiveStep, call: str, spelled: str) -> list[str]:
    """One step of the real walk the policy answers with its stated rejection."""
    return [
        f"/** `{step.name}`, answered by a real supervisor's policy as `{step.refused}`. */",
        f"async function step{pascal(step.name)}(client: Client, proxy: Recording) {{",
        f'  await ready(client, world.print_id, "{step.state}");',
        "",
        f"  const refused = await client.{spelled}({call}).catch((raised: unknown) => raised);",
        "",
        "  expect(refused).toBeInstanceOf(Rejected);",
        "  if (!(refused instanceof Rejected)) {",
        f'    throw new Error("`{step.name}`: the refusal did not arrive as a rejection");',
        "  }",
        f'  expect(refused.reason).toHaveProperty("{step.refused}");',
        "  const seen = proxy.last();",
        f'  expect(seen.method).toBe("{step.method}");',
        f"  expect(seen.target).toBe({_live_target(step)});",
        "  expect(seen.status).toBe(409);",
        *_live_body(step),
        f'  same("{step.name}", refused.answer, seen.answer);',
        "}",
        "",
    ]


def _live_declined_step(step: LiveStep, call: str, spelled: str) -> list[str]:
    """One step of the real walk the server declines in its own error shape."""
    said = json.dumps(step.declined)
    return [
        f"/** `{step.name}`, declined by a real supervisor for want of what it needs. */",
        f"async function step{pascal(step.name)}(client: Client, proxy: Recording) {{",
        f'  await ready(client, world.print_id, "{step.state}");',
        "",
        f"  const declined = await client.{spelled}({call}).catch((raised: unknown) => raised);",
        "",
        "  expect(declined).toBeInstanceOf(Refused);",
        "  if (!(declined instanceof Refused)) {",
        f'    throw new Error("`{step.name}`: the refusal arrived in no words of the server");',
        "  }",
        f"  expect(declined.status).toBe({DECLINED_STATUS});",
        f"  expect(declined.detail).toBe({said});",
        "  const seen = proxy.last();",
        f'  expect(seen.method).toBe("{step.method}");',
        f"  expect(seen.target).toBe({_live_target(step)});",
        f"  expect(seen.status).toBe({DECLINED_STATUS});",
        *_live_body(step),
        "}",
        "",
    ]


def emit_live(contract: Contract) -> str:
    """The whole generated walk of the Node client, against a real supervisor."""
    from contract_codegen.walk import REASON, plan_live, rejected_live

    steps = plan_live(contract)
    lines = [
        "/**",
        *(
            f" *{f' {line}' if line else ''}"
            for line in banner(
                "", "the Node client's walk over every operation, against a real supervisor"
            ).split("\n")
        ),
        " *",
        *(
            f" *{f' {line}' if line else ''}"
            for line in wrapped(
                "Every method this client exposes is driven against the **real** "
                "printobserver supervisor — the program this repository builds, over the "
                "OctoPrint `just octoprint-up` started, holding a print and a stored "
                "image the supervisor's own ingress opened. A recording proxy sits in "
                "front of it, so what each assertion is against is the request that "
                "supervisor received and the answer it actually sent."
            )
        ),
        " *",
        *(
            f" *{f' {line}' if line else ''}"
            for line in wrapped(
                "The order is the one a real machine admits: a printer is a state "
                "machine and the policy refuses an action that is not valid from where "
                "it is. It ends with the machine printing, where the bring-up left it."
            )
        ),
        " */",
        "",
        'import { afterAll, beforeAll, expect, test } from "bun:test";',
        'import { mkdtempSync } from "node:fs";',
        'import { tmpdir } from "node:os";',
        'import { join } from "node:path";',
        'import { Client } from "../src/client.ts";',
        'import type { JobManifest } from "../src/contract.ts";',
        'import { Refused, Rejected } from "../src/surface.ts";',
        'import { Recording, ready, same, warmed } from "./live.ts";',
        'import { SETUP_TIMEOUT_MS, Standing, type Supervisor } from "./world.ts";',
        "",
        "/** The reason every mutating call of this walk carries. */",
        f'const REASON = "{REASON}";',
        "",
        "let standing: Standing;",
        "let world: Supervisor;",
        "",
        "beforeAll(async () => {",
        "  standing = await Standing.standing(",
        '    mkdtempSync(join(tmpdir(), "printobserver-live-")),',
        "  );",
        "  world = standing.at;",
        "}, SETUP_TIMEOUT_MS);",
        "",
        "afterAll(async () => {",
        "  await standing.stop();",
        "});",
        "",
        "/**",
        " * The manifest this walk writes and starts a print under.",
        " *",
        " * It narrows nothing: what the walk needs is every adjustment the envelope",
        " * allows to be answered, and a narrowing here would refuse one for a reason",
        " * that is not what this walk is about.",
        " */",
        "function manifest(at: Supervisor): JobManifest {",
        "  return {",
        "    file_name: at.file_name,",
        '    material: "PLA",',
        "    nozzle_diameter_mm: 0.4,",
        '    slicer_profile: "the walk over every operation",',
        '    sheet: "smooth-pei",',
        "    allowed: {},",
        "    metadata: {},",
        "  };",
        "}",
        "",
    ]

    for step in steps:
        call = ", ".join(_live_argument(token) for _, token in step.arguments)
        spelled = method_name(step.name, "typescript")
        if step.refused:
            lines += _live_refused_step(step, call, spelled)
            continue
        if step.declined:
            lines += _live_declined_step(step, call, spelled)
            continue
        lines += [
            f"/** `{step.name}`, answered by a real supervisor. */",
            f"async function step{pascal(step.name)}(client: Client, proxy: Recording) {{",
            f'  await ready(client, world.print_id, "{step.state}");',
            *(["  await warmed(client, world.print_id);"] if step.warmed else []),
            "",
            f"  const answered = await client.{spelled}({call});",
            "",
            "  const seen = proxy.last();",
            f'  expect(seen.method).toBe("{step.method}");',
            f"  expect(seen.target).toBe({_live_target(step)});",
            "  expect(seen.status).toBe(200);",
            *_live_body(step),
            f'  same("{step.name}", answered, seen.answer);',
            *(
                [
                    "  // Every step after this one is about the print the start opened.",
                    "  world = { ...world, print_id: answered.record.print_id };",
                ]
                if step.follows
                else []
            ),
            "}",
            "",
        ]

    lines += [
        "// llmlint: ignore[expensive_tests_stay_behind_their_own_edge] See suppressions.toml.",
        'test("every method is answered by a real supervisor", async () => {',
        "  await using proxy = new Recording(world.server);",
        "  const client = new Client({",
        "    server: proxy.url,",
        '    actor: "operator",',
        "    credential: world.credential,",
        "  });",
        "",
        *(f"  await step{pascal(step.name)}(client, proxy);" for step in steps),
        "",
        f"  expect(proxy.calls()).toBeGreaterThanOrEqual({len(steps)});",
        "}, 900_000);",
        "",
    ]

    for step in rejected_live(contract):
        call = ", ".join(_live_argument(token) for _, token in step.arguments)
        spelled = method_name(step.name, "typescript")
        lines += [
            f"/** `{step.name}`, refused by a real supervisor's own policy. */",
            f"async function refused{pascal(step.name)}(client: Client, proxy: Recording) {{",
            f"  const refused = await client.{spelled}({call}).catch((raised: unknown) => raised);",
            "",
            "  expect(refused).toBeInstanceOf(Rejected);",
            "  if (!(refused instanceof Rejected)) {",
            f'    throw new Error("`{step.name}`: the refusal did not arrive as a rejection");',
            "  }",
            '  expect(refused.reason).toHaveProperty("actor_may_not_request");',
            "  const seen = proxy.last();",
            "  expect(seen.status).toBe(409);",
            f'  same("{step.name}", refused.answer, seen.answer);',
            "}",
            "",
        ]

    lines += [
        "/**",
        " * Every action, refused by a real supervisor's own policy, as a typed rejection.",
        " *",
        " * One client acting as the operator — the one identity its credential is —",
        " * against a supervisor whose envelope grants the operator nothing, about the",
        " * print its machine is running: the policy refuses an action against an ended",
        " * print before it asks about the grant. It takes that decision before it looks",
        " * at the state, the interval or the bounds, so every action is refused from",
        " * wherever the machine happens to be, and nothing moves.",
        " */",
        "// llmlint: ignore[expensive_tests_stay_behind_their_own_edge] See suppressions.toml.",
        'test("every action is refused as a typed rejection by a real supervisor", async () => {',
        "  const refusing = await Standing.standing(",
        '    mkdtempSync(join(tmpdir(), "printobserver-refusing-")),',
        "    true,",
        "  );",
        "  const shared = world;",
        "  try {",
        "    world = refusing.at;",
        "    await using proxy = new Recording(world.server);",
        "    const client = new Client({",
        "      server: proxy.url,",
        '      actor: "operator",',
        "      credential: world.credential,",
        "    });",
        "    const active = (await client.prints()).active;",
        "    if (active) {",
        "      world = { ...world, print_id: active };",
        "    }",
        "",
        *(
            f"    await refused{pascal(step.name)}(client, proxy);"
            for step in rejected_live(contract)
        ),
        "  } finally {",
        "    world = shared;",
        "    await refusing.stop();",
        "  }",
        "}, 900_000);",
    ]
    return "\n".join(lines).rstrip("\n") + "\n"
