"""What the client's contract check admits, held to declarations the readers depend on.

`conforms` walks the shape table generated from the contracts. These hold it to
the declarations whose rules are not plain types: a member declared as the
null scalar, which a valid document sends as null; a recovery allowance, whose
`allowed` is false exactly when its `refusal` is sent; and a member left
optional, which a valid document leaves out or sends of its declared shape,
never as null.
"""

from __future__ import annotations

import pytest
from printobserver_sdk._shapes import conforms
from printobserver_sdk.contract import SHAPES
from repo_checks.expect import equal

#: An instant as the contracts write one.
AT = "2026-10-27T12:00:00Z"


def test_a_member_declared_null_is_read_only_as_null() -> None:
    """An unchecked detector's `since` is the null scalar: null is it, an instant is not."""
    equal(conforms({"status": "unchecked", "since": None}, "DetectorHealth"), True)
    equal(conforms({"status": "unchecked", "since": AT}, "DetectorHealth"), False)
    equal(conforms({"status": "available", "since": AT}, "DetectorHealth"), True)
    equal(conforms({"status": "lost", "since": AT}, "DetectorHealth"), False)


def test_an_allowance_is_read_only_when_its_two_halves_agree() -> None:
    """Allowed with no refusal, or refused with one; either contradiction, or a null, is not."""
    for agreeing in (
        {"action": "recover_lift", "allowed": True},
        {"action": "recover_heat", "allowed": False, "refusal": "z_untrusted"},
    ):
        equal(conforms(agreeing, "ActionAllowance"), True, describing=f"{agreeing!r}")
    for contradiction in (
        {"action": "recover_lift", "allowed": True, "refusal": "z_untrusted"},
        {"action": "recover_heat", "allowed": False},
        {"action": "recover_lift", "allowed": True, "refusal": None},
    ):
        equal(conforms(contradiction, "ActionAllowance"), False, describing=f"{contradiction!r}")


def test_an_optional_member_is_left_out_or_of_its_shape_never_null() -> None:
    """A park's `clearance_asserted` is an optional flag: absent or a boolean, never null."""
    equal(conforms({"action": "recover_park"}, "RecoveryAction"), True)
    equal(conforms({"action": "recover_park", "clearance_asserted": True}, "RecoveryAction"), True)
    equal(conforms({"action": "recover_park", "clearance_asserted": None}, "RecoveryAction"), False)


def _readiness(printer_id: object) -> dict[str, object]:
    """A ready check of the failure detector naming `printer_id`."""
    return {
        "ready": True,
        "printer_id": printer_id,
        "printer_source": "found",
        "reason": None,
        "next_step": None,
    }


def test_a_printer_id_is_read_only_at_or_above_its_bound_of_1() -> None:
    """Obico numbers its printers from 1, so a printer id below that is no printer's."""
    for printer_id, admitted in ((1, True), (7, True), (0, False), (-3, False), (1.5, False)):
        equal(
            conforms(_readiness(printer_id), "DetectorReadiness"),
            admitted,
            describing=f"{printer_id!r}",
        )


def test_an_integer_alias_is_held_to_each_inclusive_bound_it_declares(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """Below a minimum and above a maximum are refused; each edge is admitted."""
    integer = {"scalar": "integer"}
    monkeypatch.setitem(SHAPES, "Bounded", {"alias": integer, "minimum": 2, "maximum": 5})
    monkeypatch.setitem(SHAPES, "Ceiling", {"alias": integer, "maximum": 5})
    cases = ((1, False), (2, True), (5, True), (6, False), ("3", False), (True, False))
    for value, admitted in cases:
        equal(conforms(value, "Bounded"), admitted, describing=f"{value!r}")
    equal(conforms(-100, "Ceiling"), True)
    equal(conforms(5, "Ceiling"), True)
    equal(conforms(6, "Ceiling"), False)
