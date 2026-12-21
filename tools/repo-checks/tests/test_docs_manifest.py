"""The command surface's start entry names the manifest as its schema has it.

A reader composing a start from that entry alone has to send a manifest the
server reads, so the entry names every field the generated `JobManifest` schema
requires and shows one whole command carrying them. Each test breaks one of
those in a copy of the tree, or moves the schema under an unchanged entry, and
the reference check refuses it naming what differs.
"""

from __future__ import annotations

import json
from collections.abc import Callable

from closures import closure
from repo_checks.checks_docs import reference
from repo_checks.expect import refused_naming
from treecopy import Tree

CLOSURE = closure("docs-reference")

SURFACE = "skills/printobserver/reference/command-surface.md"
SCHEMA = "schemas/printobserver-core/JobManifest.json"
ENTRY = "`start-print` entry"


def test_an_entry_naming_too_few_fields_is_refused(tree: Callable[[], Tree]) -> None:
    """A field the schema requires and the entry's list leaves out is named."""
    copy = tree()
    copy.edit(SURFACE, "`slicer_profile`, `allowed` and `metadata`, and", "`allowed`, and")

    refused_naming(reference(copy.repo), ENTRY, "must carry", "`slicer_profile`")


def test_an_entry_naming_no_fields_is_refused(tree: Callable[[], Tree]) -> None:
    """An entry stating no field list at all is told which to name."""
    copy = tree()
    copy.edit(SURFACE, "The manifest must carry", "The manifest holds")

    refused_naming(reference(copy.repo), ENTRY, "names no field", "`metadata`")


def test_a_whole_command_leaving_a_field_out_is_refused(tree: Callable[[], Tree]) -> None:
    """The entry's command carries every field the schema requires."""
    copy = tree()
    copy.edit(SURFACE, '"slicer_profile":"PROFILE",', "")

    refused_naming(reference(copy.repo), ENTRY, "leaves out", "`slicer_profile`")


def test_an_entry_with_no_whole_command_is_refused(tree: Callable[[], Tree]) -> None:
    """An entry whose example is gone is refused for showing none."""
    copy = tree()
    copy.edit(SURFACE, "$ printobserver start-print --actor", "printobserver start-print --actor")

    refused_naming(reference(copy.repo), ENTRY, "shows no whole command", "`--manifest`")


def test_a_field_the_schema_newly_requires_is_refused(tree: Callable[[], Tree]) -> None:
    """A schema that grows a required field refuses the entry that still names the old set."""
    copy = tree()
    schema = json.loads(copy.read(SCHEMA))
    schema["required"].append("sheet")
    copy.write(SCHEMA, json.dumps(schema))

    found = reference(copy.repo)
    refused_naming(found, ENTRY, "must carry", "`sheet`")


def test_a_field_the_schema_does_not_declare_is_refused(tree: Callable[[], Tree]) -> None:
    """The entry's command carries no field the schema has never heard of."""
    copy = tree()
    copy.edit(SURFACE, '"metadata":{}}', '"metadata":{},"profile":"x"}')

    refused_naming(reference(copy.repo), ENTRY, "does not declare", "`profile`")


def test_a_command_whose_manifest_is_not_json_is_refused(tree: Callable[[], Tree]) -> None:
    """A whole command whose manifest no reader can parse shows nothing whole."""
    copy = tree()
    copy.edit(SURFACE, '--manifest \'{"file_name"', "--manifest '{file_name")

    refused_naming(reference(copy.repo), ENTRY, "is not JSON")


def test_an_absent_schema_is_named(tree: Callable[[], Tree]) -> None:
    """With no schema to hold the entry to, the check says so rather than passing."""
    copy = tree()
    copy.remove(SCHEMA)

    refused_naming(reference(copy.repo), "no `JobManifest` schema")
