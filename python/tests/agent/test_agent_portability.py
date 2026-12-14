"""Model source restrictions are a per-message compatibility check."""

import asyncio

from agent_fake_core import in_process

from hotend_agent.portability import SourceTarget
from hotend_agent.tools import ToolProxy


def test_export_target_checks_nested_scopes_and_imports_without_running_code():
    target = SourceTarget.parse("Allowed imports: math, build123d\nAllowed builtins: range, list")
    assert target
    assert target.conflict("from math import pi\npairs = [x for x in reversed(range(4))]") == (
        "Export target excludes builtins reversed. Use supported equivalents without changing "
        "the geometry or parameters.")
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
