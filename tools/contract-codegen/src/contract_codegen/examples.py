"""One canonical value of every shape, built from the shape itself.

The walk each client's generated tier runs needs two things the schemas can
give it and nobody should write by hand: a document of each answer shape for
the stub host to answer, and a value of each request shape for the method to
be called with. Both are built here, from the same model the types are
generated from — so a shape that gains a field gains it in the walk as well,
and a walk cannot fall behind the client it drives.

The values are deliberately dull and fixed. Nothing here is asserted *about*;
what the walk asserts is that the client sent what the operation declares and
answered, field for field, what the host sent.
"""

from __future__ import annotations

from dataclasses import dataclass

from contract_codegen.model import (
    ENVELOPE,
    KIND_FIELD,
    PAYLOAD_FIELD,
    Alias,
    AnyValue,
    Contract,
    Enumeration,
    Field,
    ListOf,
    MapOf,
    Nullable,
    Operation,
    Ref,
    Scalar,
    Struct,
    TypeExpr,
    Union,
)

#: The one string every string-shaped value takes. It is a well-formed
#: identifier so that a value used as a path segment needs no escaping, and it
#: is the same everywhere so that a walk reads as one value travelling rather
#: than as a set of distinct ones.
TEXT = "0198f0a1-2b3c-7d4e-8f90-123456789abc"

#: The one number every number-shaped value takes. Exact in binary, so it
#: survives three languages' JSON writers unchanged.
NUMBER = 1.5

#: The one whole number every integer-shaped value takes.
INTEGER = 7

#: What a shape that refers to itself is given. The contracts declare no such
#: shape today; a value is still needed, because a builder that recursed
#: forever would hang the generator rather than report anything.
CYCLE: dict[str, object] = {}

#: What a value of any form is given where nothing says which form: an object
#: rather than a scalar, so that a client which flattened or coerced what it
#: carried opaquely fails the walk's equality.
ANYTHING: dict[str, object] = {"anything": TEXT}

#: A kind no client knows, for the walk to drive the kind table's other answer
#: with. No crate declares it, and the codegen refuses a payload marked with it
#: only by the ordinary rule that a kind has one owner.
UNKNOWN_KIND = "kind_from_a_newer_server"


class ExampleError(ValueError):
    """A shape no canonical value can be built for."""


def value_of(shape: TypeExpr, contract: Contract, seen: frozenset[str] = frozenset()) -> object:
    """One canonical value of one shape.

    Raises:
        ExampleError: If the shape names a type the contract does not declare.
    """
    match shape:
        case Ref(name):
            if name in seen:
                return CYCLE
            declaration = contract.by_name.get(name)
            if declaration is None:
                msg = f"`{name}` is not a type the contract declares"
                raise ExampleError(msg)
            return _declared(declaration, contract, seen | {name})
        case Scalar("string"):
            return TEXT
        case Scalar("number"):
            return NUMBER
        case Scalar("integer"):
            return INTEGER
        case Scalar("null"):
            return None
        case Scalar("boolean"):
            return True
        case Scalar(kind):
            msg = f"`{kind}` is not a scalar a canonical value can be built for"
            raise ExampleError(msg)
        case ListOf(item, _, length):
            # A list fixed at one length is answered at that length, which a
            # client holding it as an array refuses any other.
            return [value_of(item, contract, seen) for _ in range(length or 1)]
        case MapOf(item):
            return {"feedrate": value_of(item, contract, seen)}
        case Nullable(inner):
            return value_of(inner, contract, seen)
        case AnyValue():
            return dict(ANYTHING)
    msg = f"{shape!r} is not a shape a canonical value can be built for"
    raise ExampleError(msg)


def _fields(
    fields: tuple[Field, ...], contract: Contract, seen: frozenset[str]
) -> dict[str, object]:
    """A canonical value of every property of one object shape.

    Every property, optional ones included: a client that dropped a value the
    answer carried would be one the walk's own equality catches, and it can
    only catch it for a value that was there.
    """
    value = {entry.name: value_of(entry.type, contract, seen) for entry in fields}
    # A flag held in step with an optional sibling is false exactly when that
    # sibling is sent, and every sibling is sent here.
    value.update({entry.name: False for entry in fields if entry.paired_with})
    return value


def _declared(declaration: object, contract: Contract, seen: frozenset[str]) -> object:
    """One canonical value of one named type.

    Raises:
        ExampleError: If the declaration is one no value can be built for.
    """
    match declaration:
        case Alias(_, target, _):
            return value_of(target, contract, seen)
        case Enumeration(name, _, values):
            if not values:
                msg = f"`{name}` admits no value at all"
                raise ExampleError(msg)
            return values[0][0]
        case Struct(_, _, fields, variants, tag_field) if tag_field:
            arm = variants[0]
            return {
                **_fields(fields, contract, seen),
                tag_field: arm.tag,
                **_fields(arm.fields, contract, seen),
            }
        case Struct(name, _, fields, _, _) if name == ENVELOPE and contract.event_kinds:
            # The envelope's example is under the first declared kind and
            # carries that payload type's own example, so a client's kind
            # table has something to read out of it.
            first = contract.event_kinds[0]
            return {
                **_fields(fields, contract, seen),
                KIND_FIELD: first.name,
                PAYLOAD_FIELD: value_of(Ref(first.payload), contract, seen),
            }
        case Struct(_, _, fields, _, _):
            return _fields(fields, contract, seen)
        case Union(name, _, variants, tag_field):
            if not variants:
                msg = f"`{name}` admits no arm at all"
                raise ExampleError(msg)
            arm = variants[0]
            if tag_field:
                return {tag_field: arm.tag, **_fields(arm.fields, contract, seen)}
            if arm.unit:
                return arm.tag
            if arm.payload is not None:
                return {arm.tag: value_of(arm.payload, contract, seen)}
            return {arm.tag: _fields(arm.fields, contract, seen)}
    msg = f"{declaration!r} is not a declaration a canonical value can be built for"
    raise ExampleError(msg)


def answer_of(operation: Operation, contract: Contract) -> object:
    """The document a stub host answers one operation with."""
    return value_of(Ref(operation.answer), contract)


def rejection_of(operation: Operation, contract: Contract) -> object:
    """The document a stub host refuses one operation with.

    The policy's own refusal, which is the same shape as an acceptance carrying
    a decision that is a refusal. A print action's answer carries its decision
    in its record, and its refusal is the one that carries a value asked for
    and a range allowed, because that is the one a caller acts on. A spool
    command's answer carries its decision at the top, and its refusal is the
    ledger's, which says why as a tagged cause beside a sentence.
    """
    answered = value_of(Ref(operation.rejection), contract)
    if not isinstance(answered, dict):
        msg = f"`{operation.name}` answers something a refusal cannot be built from"
        raise ExampleError(msg)
    match answered:
        case {"record": dict() as record}:
            return {
                **answered,
                "record": {
                    **record,
                    "decision": {
                        "rejected": {
                            "out_of_bounds": {
                                "adjustable": value_of(Ref("Adjustable"), contract),
                                "requested": NUMBER,
                                "allowed": {"min": 0.5, "max": 1.25},
                            }
                        }
                    },
                },
            }
        case {"action": _, "detail": _, "decision": _}:
            # A recovery's answer names its action and carries its own decision.
            bounds = {"field": "mm", "requested": NUMBER, "allowed": {"min": 0.5, "max": 1.25}}
            return {**answered, "decision": {"rejected": {"out_of_bounds": bounds}}}
        case {"setting": _, "decision": _}:
            # Keeping a setting is refused in a shape of its own.
            forbidden = {"actor_class": "agent", "action": "hold_setting"}
            return {**answered, "decision": {"rejected": {"actor_may_not_request": forbidden}}}
        case {"decision": _}:
            refusal = {"cause": {"cause": "unknown_spool", "spool_id": TEXT}, "message": TEXT}
            return {**answered, "decision": {"rejected": {"spool_refused": refusal}}}
    msg = f"`{operation.name}` answers no record and no decision for a refusal to be taken on"
    raise ExampleError(msg)


def is_ledger_refusal(rejection: object) -> bool:
    """Whether one refusal document is the spool ledger's rather than the policy's."""
    return (
        isinstance(rejection, dict)
        and "record" not in rejection
        and not is_recovery_refusal(rejection)
        and not is_hold_refusal(rejection)
    )


def is_hold_refusal(rejection: object) -> bool:
    """Whether one refusal document is of a request to keep a setting."""
    return isinstance(rejection, dict) and "setting" in rejection


def is_recovery_refusal(rejection: object) -> bool:
    """Whether one refusal document is a recovery's rather than the policy's."""
    return isinstance(rejection, dict) and "action" in rejection and "detail" in rejection


def argument_of(shape: TypeExpr, contract: Contract) -> object:
    """One canonical value a generated method is called with."""
    return value_of(shape, contract)


def envelope_of(contract: Contract, kind: str, payload: object) -> dict[str, object]:
    """One event under a kind, carrying a payload, with every other field canonical.

    Raises:
        ExampleError: If the contract declares no envelope to build one of.
    """
    example = value_of(Ref(ENVELOPE), contract)
    if not isinstance(example, dict):
        msg = f"`{ENVELOPE}` is not an object for an event to be built as"
        raise ExampleError(msg)
    return {**example, KIND_FIELD: kind, PAYLOAD_FIELD: payload}


@dataclass(frozen=True, slots=True)
class KnownEvent:
    """One event under a kind the clients know, with the payload type it reads as."""

    #: The kind the event is under.
    kind: str
    #: The declared type its payload has.
    payload_type: str
    #: The event itself, carrying that type's example value as its payload.
    event: dict[str, object]


def known_event(contract: Contract) -> KnownEvent:
    """One event under the first declared kind, carrying that payload type's example.

    Raises:
        ExampleError: If the contract declares no event kind at all.
    """
    if not contract.event_kinds:
        msg = "the contract declares no event kind for a known event to be built under"
        raise ExampleError(msg)
    first = contract.event_kinds[0]
    return KnownEvent(
        kind=first.name,
        payload_type=first.payload,
        event=envelope_of(contract, first.name, value_of(Ref(first.payload), contract)),
    )


def unknown_event(contract: Contract) -> dict[str, object]:
    """One event under a kind no client knows, carrying a payload of some form."""
    return envelope_of(contract, UNKNOWN_KIND, dict(ANYTHING))
