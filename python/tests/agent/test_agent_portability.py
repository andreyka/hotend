"""Model source restrictions are a per-message compatibility check."""

import asyncio

from agent_fake_core import in_process

from hotend_agent.portability import SourceTarget
from hotend_agent.tools import ToolProxy


def test_export_target_checks_nested_scopes_and_imports_without_running_code():
    target = SourceTarget.parse("Allowed imports: math, build123d\nAllowed builtins: range, list")
    assert target
    assert target.conflict("from math import pi\npairs = [x for x in reversed(range(4))]") == (
        "Export target excludes builtins reversed. For a sliceable sequence, iterate over "
        "seq[::-1]. Use supported equivalents without changing the geometry or parameters.")
    assert "imports os" in target.conflict("import os as other\nraise RuntimeError()")
    assert not target.conflict("import math as m\ndef build(p, ctx): return m.pi")
    assert not target.conflict("def f(reversed): return reversed([1, 2])")
    assert not target.conflict("def reversed(x): return x[::-1]\na = reversed([1])")
    assert not target.conflict("from math import sqrt as reversed\nv = reversed(9)")
    assert not target.conflict("not valid code!")
    assert SourceTarget.parse("How do I import math?") is None
    assert SourceTarget.parse("Allowed imports: none").conflict("import math")


def test_incompatible_source_never_replaces_the_working_version():
    async def scenario():
        async with in_process() as (core, channel):
            policy = SourceTarget.parse(
                "The app allows imports from build123d, math and numpy\n"
                "and the following builtins only: range\nlist zip.")
            proxy = ToolProxy(channel, core.run_id, lambda _: None, target=policy)
            skipped = await proxy.call("write_model_code", {"code": "x = reversed([1])"}, "a")
            result = await proxy.call("write_model_code", {"code": "x = [1][::-1]"}, "b")
            return skipped, result, core

    skipped, result, core = asyncio.run(scenario())
    assert "reversed" in skipped and "No version was saved" in skipped
    assert core.tool_calls == [("write_model_code", {"code": "x = [1][::-1]"})]
    assert "status: ok" in result


def test_restricted_session_hides_fragment_edits_without_mutating_normal_tools():
    from agent_fake_core import run_params

    from hotend_agent.runner import Session

    async def scenario():
        async with in_process() as (core, channel):
            opts = run_params(core, "build a housing")
            regular = Session(channel, opts)
            filtered = Session(channel, dict(opts, export_target="Allowed imports: build123d"))
            assert "edit_features" in {tool.name for tool in regular._tools}
            assert {tool.name for tool in filtered._tools} == {
                tool.name for tool in regular._tools} - {"edit_features"}
            assert len(regular._tool_specs) == len(opts["tools"])
            assert filtered._tool_specs != regular._tool_specs

    asyncio.run(scenario())


def test_explicit_lists_wrap_without_granting_names_from_following_prose():
    target = SourceTarget.parse(
        "Allowed imports:\n- math,\n- itertools and collections\nUse sys and os for diagnostics.\n"
        "Allowed builtins: abs, len,\n  max range\n  list zip\nDo not use print or sum.")
    assert target == SourceTarget(frozenset({"math", "itertools", "collections"}),
                                  frozenset({"abs", "len", "max", "range", "list", "zip"}))
    assert not target.conflict("import itertools\ncoords = list(zip(xs, ys))")
    assert "imports sys and builtins print" in target.conflict("import sys\nprint(xs)")
    assert SourceTarget.parse("The editor allows imports from many different packages.") is None
    assert SourceTarget.parse("Builtins only:\nnone") == SourceTarget(None, frozenset())
    assert SourceTarget.parse("Allowed imports: \nAllowed builtins:") is None


def test_natural_lists_can_end_at_a_period_or_the_end_of_the_message():
    message = (
        "The destination allows imports from math, itertools and collections\n"
        "and the following builtins only: abs all any\nlen max sum zip")
    expected = SourceTarget(frozenset({"math", "itertools", "collections"}),
                            frozenset({"abs", "all", "any", "len", "max", "sum", "zip"}))
    assert SourceTarget.parse(message) == expected
    assert SourceTarget.parse(message + ". Print the result.") == expected
    assert SourceTarget.parse(message.replace("builtins only", "builtins\nonly")) == expected
    assert SourceTarget.parse("Allowed imports: none\n" + message).imports == frozenset()
    assert SourceTarget.parse(
        "Allowed imports: `math`, `ShapeKit`; Allowed builtins: ValueError, sum."
    ) == SourceTarget(frozenset({"math", "ShapeKit"}), frozenset({"ValueError", "sum"}))


def test_hints_distinguish_globals_from_local_bindings_and_attributes():
    target = SourceTarget.parse("Allowed builtins: none")
    assert target and not target.conflict(
        "def local(sorted):\n"
        "    return lambda xs: sorted(xs)\n"
        "ys = [item.sorted for item in xs]\n"
        "zs = [reversed for reversed in xs]")
    issue = target.conflict(
        "def local(sorted): return sorted(xs)\n"
        "def other(xs): return sorted(xs)")
    assert "builtins sorted" in issue and "sort a copy" in issue
    assert "builtins sorted" in target.conflict("#" + " " * 210_000 + "\nsorted(xs)")


def test_review_fixes_also_check_the_makers_restrictions_before_writing():
    from agent_fake_core import run_params

    from hotend_agent.runner import Session

    async def scenario():
        async with in_process() as (core, channel):
            opts = run_params(core, "Recheck the housing", review_fix=True, look=False,
                              export_target="Allowed imports: math\nAllowed builtins:\nlen range")
            session = Session(channel, opts)
            assert "edit_features" not in {tool.name for tool in session._tools}
            issue = await session._proxy.call("write_model_code", {"code": "sorted(xs)"}, "a")
            assert "builtins sorted" in issue and "No version was saved" in issue
            replacement = {"code": "indices = range(len(xs))"}
            result = await session._proxy.call("write_model_code", replacement, "b")
            assert "status: ok" in result
            assert core.tool_calls == [("write_model_code", replacement)]

    asyncio.run(scenario())
