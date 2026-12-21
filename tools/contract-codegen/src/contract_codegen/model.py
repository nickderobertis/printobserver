"""The shapes a generated client is written from.

One model, three emitters. Everything a language-specific emitter needs to know
about a contract type is here, so that a shape the contracts grow is read once
rather than three times — and so that the three clients cannot come to disagree
about what a shape is by disagreeing about how to read it.
"""

from __future__ import annotations

from dataclasses import dataclass, field


@dataclass(frozen=True, slots=True)
class Ref:
    """One of the contracts' own named types."""

    name: str


@dataclass(frozen=True, slots=True)
class Scalar:
    """A value with no name of its own: a string, a number, a flag."""

    #: `string`, `number`, `integer` or `boolean`.
    kind: str


@dataclass(frozen=True, slots=True)
class ListOf:
    """A sequence of one shape."""

    item: TypeExpr
    #: Whether the schema bounds it with `minItems: 1`: a list that is never
    #: empty, which no generated client yet has a type for.
    non_empty: bool = False
    #: The one length the schema allows it, when `minItems` and `maxItems`
    #: are equal: a fixed number of values that mean something only together,
    #: such as a rectangle's four edges.
    length: int | None = None


@dataclass(frozen=True, slots=True)
class MapOf:
    """An object keyed by strings, whose values are all one shape."""

    value: TypeExpr


@dataclass(frozen=True, slots=True)
class Nullable:
    """A shape that may also be absent or null."""

    inner: TypeExpr


@dataclass(frozen=True, slots=True)
class AnyValue:
    """A JSON value of any form.

    The event envelope's payload is one: its form is the kind's own, declared
    by whichever domain owns the kind, so the envelope constrains it not at
    all. A client carries it opaquely and reads a typed payload out of it
    through the kind table.
    """


TypeExpr = Ref | Scalar | ListOf | MapOf | Nullable | AnyValue


@dataclass(frozen=True, slots=True)
class Field:
    """One property of an object shape."""

    name: str
    type: TypeExpr
    required: bool
    doc: str
    # An optional field whose null is sent and means something its absence
    # does not, so a client that re-serializes it keeps the two apart.
    null_is_sent: bool = False
    # The field this one is held in step with by the declaring type's own
    # reading, which a generated struct of two independent fields cannot be.
    paired_with: str = ""
    # A boolean both of whose values are real states of what it describes,
    # which the declaring type's own field says why it is not an enum.
    two_valued_fact: bool = False
    # A string the server deliberately reads unvalidated, because what it
    # does with a malformed one is a refusal of its own rather than a body it
    # cannot read; the declaring field's own suppression says why.
    unchecked_text: bool = False


@dataclass(frozen=True, slots=True)
class Variant:
    """One arm of a union, in one of the three shapes an arm takes.

    An arm carrying nothing travels as its own tag. An arm carrying one shape
    that has a name of its own travels as that shape under the tag, and is
    `payload`. An arm carrying an object nobody named travels as that object's
    own properties under the tag, and is `fields`.
    """

    tag: str
    doc: str
    fields: tuple[Field, ...] = ()
    payload: TypeExpr | None = None

    @property
    def unit(self) -> bool:
        """Whether this arm carries nothing but its own tag."""
        return not self.fields and self.payload is None


@dataclass(frozen=True, slots=True)
class Alias:
    """A named type that is another shape under a name of its own."""

    name: str
    target: TypeExpr
    doc: str
    # Whether its schema constrains the string or number it names — a pattern,
    # a format, a length, a bound — which a client alias of the bare scalar
    # does not enforce.
    constrained: bool = False
    # The inclusive bounds an integer's schema declares, which the reading
    # clients' shape checks hold a value to; None where it declares none.
    minimum: int | None = None
    maximum: int | None = None


@dataclass(frozen=True, slots=True)
class Enumeration:
    """A closed set of strings."""

    name: str
    doc: str
    #: Each admitted string, with the sentence the contracts give for it.
    values: tuple[tuple[str, str], ...] = ()


@dataclass(frozen=True, slots=True)
class Struct:
    """An object with named properties.

    An object may also carry a closed set of arms beside its own properties:
    the event record is one object with a `kind` naming which payload it
    carries, and every arm shares the properties every event has. `variants` is
    that set and `tag_field` the property its tag travels in, both empty for an
    object that is only its properties.
    """

    name: str
    doc: str
    fields: tuple[Field, ...] = ()
    variants: tuple[Variant, ...] = ()
    tag_field: str = ""
    # Whether the contract fixes it as flat, independent fields that only the
    # server holds to each other, which a client struct of them does not.
    fixed_flat: bool = False

    @property
    def tagged(self) -> bool:
        """Whether this object carries a closed set of arms beside its fields."""
        return bool(self.tag_field)


@dataclass(frozen=True, slots=True)
class Union:
    """A closed set of arms, distinguished by a tag.

    `tag_field` names the property the tag travels in for an *internally*
    tagged union — the action vocabulary is the one of those. Where it is
    empty the union is externally tagged: an arm with a payload travels as a
    one-property object whose property is the arm's own name, and an arm
    without one travels as that name.
    """

    name: str
    doc: str
    variants: tuple[Variant, ...] = ()
    tag_field: str = ""

    @property
    def internally_tagged(self) -> bool:
        """Whether the tag travels as a property beside the payload."""
        return bool(self.tag_field)


Declaration = Alias | Enumeration | Struct | Union


@dataclass(frozen=True, slots=True)
class Parameter:
    """One value a request to an operation carries."""

    name: str
    type: TypeExpr
    required: bool
    #: `path`, `query` or `body`.
    located: str
    #: Whether a request may carry it more than once, each item a value of its
    #: own: a query list, sent as one `name=value` per item.
    repeated: bool = False
    #: Whether it is a boolean both of whose values are real, as the field it
    #: is described from is marked.
    two_valued_fact: bool = False

    @property
    def optional(self) -> bool:
        """Whether a caller may leave this value out.

        Two ways say the same thing: a value a request need not carry, and one
        declared as its own shape or null. A generated method takes either as
        one optional argument rather than as two different ones.
        """
        return not self.required or isinstance(self.type, Nullable)

    @property
    def carried(self) -> TypeExpr:
        """The shape this value has when it is there at all."""
        return self.type.inner if isinstance(self.type, Nullable) else self.type


@dataclass(frozen=True, slots=True)
class Operation:
    """One operation the server serves, as a client calls it."""

    name: str
    method: str
    path: str
    #: `read`, `write`, or the action of the vocabulary it asks for.
    effect: str
    #: The shape a successful answer carries.
    answer: str
    #: The shape the policy's own rejection carries, for an operation that can
    #: be rejected.
    rejection: str
    parameters: tuple[Parameter, ...]
    image_path_field: str

    @property
    def mutating(self) -> bool:
        """Whether this operation changes something, so it carries a reason."""
        return self.effect != "read"

    @property
    def rejectable(self) -> bool:
        """Whether the policy can refuse this operation and answer the refusal."""
        return bool(self.rejection)

    @property
    def recovers(self) -> bool:
        """Whether this operation asks for a recovery action.

        Its refusal is a recovery's own rather than the print policy's.
        """
        return self.rejection == RECOVERY_ANSWER

    def supplied(self) -> tuple[Parameter, ...]:
        """Every value a caller of a generated method supplies, in method order.

        `actor` is not one of them: who a client is acting as is what the
        client was constructed with, so a method that took it again would let
        one call act as somebody the client is not. Required values come
        before optional ones, so that a language whose optional arguments must
        come last and one whose need not agree on the order.
        """
        taken = [parameter for parameter in self.parameters if parameter.name != ACTOR_PARAMETER]
        ordered = [parameter for parameter in taken if parameter.located == "path"]
        rest = [parameter for parameter in taken if parameter.located != "path"]
        ordered.extend(parameter for parameter in rest if not parameter.optional)
        ordered.extend(parameter for parameter in rest if parameter.optional)
        return tuple(ordered)


#: The shape a recovery action answers with, carried out or refused.
RECOVERY_ANSWER = "RecoveryAnswer"


def shape_of(expression: TypeExpr) -> dict[str, object]:
    """One type expression, as a reading client's shape table writes it."""
    match expression:
        case Ref(name):
            return {"ref": name}
        case Scalar(kind):
            return {"scalar": kind}
        case ListOf(item, non_empty):
            return {"list": shape_of(item), "non_empty": non_empty}
        case MapOf(value):
            return {"map": shape_of(value)}
        case Nullable(inner):
            return {"nullable": shape_of(inner)}
        case AnyValue():
            return {"any": True}
    msg = f"{expression!r} is not a type expression a shape is written for"
    raise TypeError(msg)


def _shaped_fields(fields: tuple[Field, ...]) -> dict[str, object]:
    """Every property of one object shape: its shape, whether it is required, and its pair.

    A property held in step with an optional sibling names it as `paired_with`:
    it is false exactly when that sibling is sent.
    """
    return {
        entry.name: {
            "shape": shape_of(entry.type),
            "required": entry.required,
            "paired_with": entry.paired_with,
        }
        for entry in fields
    }


def _shaped_variants(variants: tuple[Variant, ...]) -> dict[str, object]:
    """Every arm of one closed set: carrying nothing, one named shape, or its own fields."""
    return {
        variant.tag: {
            "unit": variant.unit,
            "payload": None if variant.payload is None else shape_of(variant.payload),
            "fields": _shaped_fields(variant.fields),
        }
        for variant in variants
    }


def shape_table(contract: Contract) -> dict[str, object]:
    """Every declaration of the contracts, as a reading client checks a document against it.

    One table, generated from the same declarations each client's types are,
    so a client holding an answer to its declared type reads no second copy of
    the contracts to do it. An object admits members it does not declare, as
    the Rust client's types do; every closed set — a name, an arm, a tag —
    admits only what it declares.

    Raises:
        TypeError: If a declaration is of no kind a shape is written for.
    """
    table: dict[str, object] = {}
    for declaration in contract.declarations:
        match declaration:
            case Alias(name, target, _, _, minimum, maximum):
                table[name] = {
                    "alias": shape_of(target),
                    **({} if minimum is None else {"minimum": minimum}),
                    **({} if maximum is None else {"maximum": maximum}),
                }
            case Enumeration(name, _, values):
                table[name] = {"enum": [value for value, _ in values]}
            case Struct(name, _, fields, variants, tag_field):
                table[name] = {
                    "struct": {
                        "fields": _shaped_fields(fields),
                        "tag_field": tag_field,
                        "variants": _shaped_variants(variants),
                    }
                }
            case Union(name, _, variants, tag_field):
                table[name] = {
                    "union": {"tag_field": tag_field, "variants": _shaped_variants(variants)}
                }
            case _:  # pragma: no cover - the model declares no fifth kind
                msg = f"{declaration!r} is not a declaration a shape is written for"
                raise TypeError(msg)
    return table


#: The value every mutating request carries saying who is asking, which a
#: client supplies from what it was constructed with rather than per call.
ACTOR_PARAMETER = "actor"

#: The value every mutating request carries saying why, which a client refuses
#: to send when it is empty — before the request is made at all.
REASON_PARAMETER = "reason"


#: The envelope every event travels in, and the two fields the kind table
#: reads: the kind's name, and the payload whose form is the kind's own.
ENVELOPE = "EventRecord"
KIND_FIELD = "kind"
PAYLOAD_FIELD = "payload"


@dataclass(frozen=True, slots=True)
class EventKind:
    """One kind of event, and the payload type declared under it.

    Read off the `x-event-kind` marker the owning crate's schema carries, so a
    kind is spelled once — on the payload type's own `KIND` — and the clients'
    tables are generated from that spelling rather than restating it.
    """

    #: The name the kind is written down under.
    name: str
    #: The declared type its payload has.
    payload: str


@dataclass(frozen=True, slots=True)
class Contract:
    """Everything the three clients are generated from."""

    version_prefix: str
    media_type: str
    declarations: tuple[Declaration, ...] = ()
    operations: tuple[Operation, ...] = ()
    #: Every declaration by name, for an emitter following a reference.
    by_name: dict[str, Declaration] = field(default_factory=dict)
    #: Every event kind any crate declares, in name order.
    event_kinds: tuple[EventKind, ...] = ()
