"""scripts/installer/hotend-setup.iss, read as text: Inno Setup is not on the build system.

What is checked: the Start entry uses WSL's windowless launcher and the one launcher in the
payload; the slicer version and size Setup names are the ones first_start.py pins, and the
download is the default choice of a page about it alone; Setup installs per person with
no offline road, refuses a WSL too old for a named install and a drive without room, and
runs every program inside the distribution without a shell between; the distribution is
known as Setup's by the identifier recorded when WSL installed it, so a run after a
failed first run goes on, and only that distribution is ever deleted; the hand-off folder
is found again from the key or the marker and defaults to the profile folder, not
Documents; Hotend must not be running when the distribution is changed, exported or
deleted; uninstall keeps Setup's key while the distribution stays, and offers a copy,
deletion without one (asked twice, No first) or cancel.
"""

from __future__ import annotations

import importlib.util
import re
import sys
from pathlib import Path

INSTALLER = Path(__file__).resolve().parents[1] / "installer"
SETUP = (INSTALLER / "hotend-setup.iss").read_text(encoding="utf-8")
CODE = SETUP.split("[Code]", 1)[1]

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


def function(name: str) -> str:
    start = CODE.index(f"function {name}(")
    return CODE[start : CODE.index("\nend;\n", start)]


# A backslash at the end of a line of Setup's script: the next line belongs to it.
LINE_GOES_ON = chr(92) + "\n"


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


def test_downloading_the_slicer_is_the_default_choice_of_its_own_page():
    assert "SlicerPage.Add('Download Bambu Studio now (needed for slicing)');" in CODE
    assert "SlicerPage.SelectedValueIndex := 0;" in CODE
    assert "if (SlicerPage.SelectedValueIndex = 0) and not SlicerInPlace then" in CODE
    assert "' --slicer ' + Slicer" in CODE
    page = CODE[CODE.index("SlicerPage := ") : CODE.index("WorkPage := Create")]
    for named in (
        "{#SlicerVersion}",
        "{#SlicerMegabytes} MB",
        "{#SlicerSource}",
        "Licence",
        "cannot use the Bambu Studio you may",
        "That one is not touched",
        "cannot slice until you run Setup again",
    ):
        assert named in page


def test_setup_runs_per_person_and_programs_inside_without_a_shell():
    assert "PrivilegesRequired=lowest" in SETUP
    assert "'-d {#Distro} -u root --cd / --exec ' + Params" in CODE
    assert "--install Ubuntu-24.04 --name {#Distro}" in CODE and "--no-launch" in CODE
    assert "--payload-info /etc/hotend/pending-payload.json" in CODE


def test_too_old_a_wsl_and_too_little_room_are_refused_with_a_plain_line():
    assert re.fullmatch(r"\d+\.\d+\.\d+", define("MinWsl"))
    start = function("InitializeSetup")
    assert "WslVersionOk()" in start and "wsl --update" in start
    assert "GetSpaceOnDisk64" in start and "{#NeedGigabytes}" in start
    assert int(define("NeedGigabytes")) >= 6
    assert "SetEnvironmentVariable('WSL_UTF8', '1');" in start
    assert "WSL said:" in function("PrepareToInstall")


def test_the_distribution_is_setups_by_the_identifier_recorded_at_install():
    prepare = function("PrepareToInstall")
    install = prepare.index("--install Ubuntu-24.04")
    record = prepare.index("'DistributionId', HotendId()")
    payload = prepare.index("'Putting Hotend in place'")
    assert install < record < payload
    ours = function("OurDistribution")
    assert "'DistributionId', Recorded" in ours and "HotendId()" in ours
    start = function("InitializeSetup")
    assert "(HotendId() <> '') and not OurDistribution()" in start
    assert "Registered := OurDistribution();" in start
    # Registered without the marker goes on as a first install, without a new --install.
    assert (
        "if not Registered then" in prepare[: prepare.index("--install Ubuntu-24.04")]
    )


def test_the_handoff_folder_is_found_again_and_defaults_to_the_profile_folder():
    assert "ExpandConstant('{%USERPROFILE}\\Hotend')" in CODE
    assert "userdocs" not in CODE
    start = function("InitializeSetup")
    assert "'HandoffFolder', StoredHandoff" in start
    assert "[''handoff'']" in start  # quotes doubled inside a Pascal string


def test_finish_writes_the_handoff_folder_into_the_marker():
    source = (INSTALLER / "first_start.py").read_text(encoding="utf-8")
    assert '"handoff": handoff.windows' in source


def test_hotend_must_not_be_running_when_the_distribution_is_changed_or_deleted():
    stop = function("StopDistribution")
    assert stop.index("HotendRunning()") < stop.index("--terminate {#Distro}")
    prepare = function("PrepareToInstall")
    assert prepare.index("StopDistribution()") < prepare.index("CopyFile(")
    uninstall = function("InitializeUninstall")
    assert uninstall.index("StopDistribution()") < uninstall.index("--export {#Distro}")


def test_uninstall_keeps_setups_key_while_the_distribution_stays():
    assert "[Registry]" not in SETUP
    uninstall = function("InitializeUninstall")
    assert "if not OurDistribution() then" in uninstall
    assert uninstall.index("--unregister {#Distro}") < uninstall.index(
        "RegDeleteKeyIncludingSubkeys"
    )


def test_uninstall_offers_a_copy_deletion_without_one_asked_twice_or_cancel():
    uninstall = function("InitializeUninstall")
    assert "['Save a copy, then delete', 'Delete without a copy']" in uninstall
    assert "MB_YESNOCANCEL" in uninstall and "IDCANCEL" in uninstall
    again = uninstall[uninstall.index("Delete without a copy? ") :]
    assert "gone for good" in again and "MB_YESNO or MB_DEFBUTTON2" in again
    assert uninstall.index("--export {#Distro}") < uninstall.index(
        "--unregister {#Distro}"
    )


def test_no_line_starts_with_a_hash_that_is_not_a_preprocessor_directive():
    # Inno Setup's preprocessor reads every line whose first character (after spaces) is
    # "#" as a directive, so a character constant such as #13#10 must not begin a line.
    directives = (
        "#define",
        "#ifndef",
        "#ifdef",
        "#if ",
        "#expr ",
        "#endif",
        "#else",
        "#error",
        "#include",
    )
    for number, line in enumerate(SETUP.splitlines(), start=1):
        stripped = line.lstrip()
        if stripped.startswith("#"):
            assert stripped.startswith(directives), f"line {number}: {line!r}"


def test_a_define_pasted_into_the_code_has_no_lone_apostrophe():
    # {#Name} is pasted into a Pascal string literal, where a lone ' ends the string.
    code = SETUP.split("[Code]", 1)[1]
    passed = {"Version", "Payload", "PayloadSha256", "Repo"}  # given to the compiler
    for name in set(re.findall(r"\{#(\w+)\}", code)) - passed:
        value = define(name).replace("''", "")
        assert "'" not in value, f"{name}: {define(name)!r}"


def test_no_support_function_that_inno_setup_7_renamed():
    # Inno Setup 7.1.1 warns that FileCopy is now CopyFile.
    assert "FileCopy(" not in SETUP


def test_only_section_headers_start_with_a_bracket():
    # The compiler reads any line whose first character (after spaces) is "[" as a section
    # header, so an array argument in the code must not begin a line.
    sections = {"[Setup]", "[Files]", "[Icons]", "[Run]", "[Code]"}
    for number, line in enumerate(SETUP.splitlines(), start=1):
        if line.lstrip().startswith("["):
            assert line in sections, f"line {number}: {line!r}"


def test_the_last_page_offers_the_start_menus_own_start_ticked_and_never_silently():
    def command(section):
        text = SETUP[SETUP.index(f"[{section}]") :].replace(LINE_GOES_ON, "")
        line = next(
            one for one in text.splitlines() if one.startswith(("Name:", "File"))
        )
        fields = dict(
            part.strip().split(": ", 1) for part in line.split(";") if ": " in part
        )
        return line, (fields["Filename"], fields["Parameters"])

    line, start = command("Run")
    assert start == command("Icons")[1]
    assert 'Description: "Start Hotend now"' in line
    flags = line[line.index("Flags:") :].split()[1:]
    assert sorted(flags) == ["nowait", "postinstall", "skipifsilent"]
