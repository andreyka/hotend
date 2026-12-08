"""scripts/installer/hotend-setup.iss, read as text: Inno Setup is not on the build system.

What is checked: the Start entry uses WSL's windowless launcher and the one launcher in the
payload; the slicer version and size Setup names are the ones first_start.py pins; finish
is told fetch or skip, and fetch only on the person's tick, which is off by default;
Setup installs per person, with no offline road; every program inside the distribution
runs without a shell between (--exec); uninstall offers the export before deleting.
"""

from __future__ import annotations

import importlib.util
import re
import sys
from pathlib import Path

INSTALLER = Path(__file__).resolve().parents[1] / "installer"
SETUP = (INSTALLER / "hotend-setup.iss").read_text(encoding="utf-8")

spec = importlib.util.spec_from_file_location(
    "first_start", INSTALLER / "first_start.py"
)
assert spec and spec.loader
first = importlib.util.module_from_spec(spec)
sys.modules[spec.name] = first
spec.loader.exec_module(first)


def define(name: str) -> str:
    found = re.search(rf'^#define {name} "([^"]*)"$', SETUP, re.MULTILINE)
    assert found, name
    return found.group(1)


def test_the_start_entry_opens_the_window_through_the_one_launcher_without_a_console():
    entry = SETUP.split("[Icons]", 1)[1].split("[", 1)[0]
    assert 'Filename: "{commonpf64}\\WSL\\wslg.exe"' in entry
    assert "-- /opt/hotend/libexec/run hotend-desktop" in entry
    assert "wsl.exe" not in entry


def test_setup_names_the_slicer_first_start_pins():
    assert define("SlicerVersion") == first.SLICER_VERSION
    assert int(define("SlicerMegabytes")) == round(first.SLICER_SIZE / 2**20)
    assert first.SLICER_VERSION in first.SLICER_URL
    assert "github.com/bambulab/BambuStudio" in define("SlicerSource")


def test_the_slicer_is_fetched_only_on_the_persons_tick():
    assert "SlicerPage.Values[0] := False;" in SETUP
    assert "if SlicerPage.Values[0] and not SlicerInPlace then" in SETUP
    assert "' --slicer ' + Slicer" in SETUP


def test_setup_runs_per_person_and_programs_inside_without_a_shell():
    assert "PrivilegesRequired=lowest" in SETUP
    assert "'-d {#Distro} -u root --cd / --exec ' + Params" in SETUP
    assert "--install Ubuntu-24.04 --name {#Distro}" in SETUP and "--no-launch" in SETUP
    assert "--payload-info /etc/hotend/pending-payload.json" in SETUP


def test_uninstall_offers_the_export_before_deleting_the_distribution():
    uninstall = SETUP.split("function InitializeUninstall", 1)[1]
    assert uninstall.index("--export {#Distro}") < uninstall.index(
        "--unregister {#Distro}"
    )
