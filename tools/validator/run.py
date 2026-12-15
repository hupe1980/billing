"""Generate fresh invoices and check pinned local validators."""

import base64
import hashlib
import io
import json
import os
import re
import subprocess
import tempfile
import zipfile
from pathlib import Path
from xml.etree import ElementTree as ET

from peppol import prepare

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
CACHE = ROOT / "target/validator"
PINS = {
    "kosit-validator-1.6.3.zip": (
        "https://github.com/itplr-kosit/validator/releases/download/v1.6.3/validator-1.6.3.zip",
        "95d5a399ff5186dae5ddb7edd9a14a9c8352610159a90bfa27d4739a8bc37822",
    ),
    "xrechnung-3.0.2-validator-configuration-2026-08-31.zip": (
        "https://github.com/itplr-kosit/validator-configuration-xrechnung/releases/download/v2026-08-31/xrechnung-3.0.2-validator-configuration-2026-08-31.zip",
        "2530cd107c414511c5d0462ec10f886910395abfca820db82e83d70bf01221a8",
    ),
    "peppol-bis-invoice-3-3.1.0.zip": (
        "https://github.com/OpenPEPPOL/peppol-bis-invoice-3/archive/refs/tags/3.1.0.zip",
        "388d42c936c3d03361670410d76ce4b15790c8c69859f28de7b2250733724835",
    ),
}


def require(ok, message):
    if not ok:
        raise ValueError(message)


def execute(args, timeout=120, **kwargs):
    return subprocess.run(args, timeout=timeout, check=True, **kwargs)


def java():
    home = os.getenv("JAVA_HOME")
    cmd = os.getenv("JAVA") or (str(Path(home) / "bin/java") if home else "java")
    brew = Path("/opt/homebrew/opt/openjdk/bin/java")
    if cmd == "java" and not os.getenv("JAVA") and brew.is_file():
        cmd = str(brew)
    try:
        version = execute([cmd, "-version"], timeout=5, capture_output=True, text=True)
        major = re.search(r'version "(\d+)', version.stderr + version.stdout)
        require(
            major and int(major[1]) >= 11, "Java 11+ required, set JAVA or JAVA_HOME"
        )
    except (OSError, subprocess.SubprocessError) as err:
        raise ValueError(
            "Install Java 11+ and set JAVA to its executable or set JAVA_HOME"
        ) from err
    return cmd


def verify(data, digest):
    require(
        hashlib.sha256(data).hexdigest() == digest,
        "SHA-256 mismatch, discard the cached input",
    )


def inputs():
    for name, (url, digest) in PINS.items():
        path = Path(os.environ.get("VALIDATOR_ARCHIVES", CACHE)) / name
        if not path.exists():
            if "VALIDATOR_ARCHIVES" in os.environ:
                raise FileNotFoundError(path)
            data = execute(
                [
                    "curl",
                    "-q",
                    "-fsSL",
                    "--proto",
                    "=https",
                    "--max-filesize",
                    "100000000",
                    url,
                ],
                stdout=subprocess.PIPE,
            ).stdout
            verify(data, digest)
            path.write_bytes(data)
        else:
            data = path.read_bytes()
            verify(data, digest)
        yield io.BytesIO(data)


def check(xml, expected):
    report = ET.parse(xml.with_name(xml.stem + "-report.xml")).getroot()
    digest = hashlib.sha256(xml.read_bytes()).digest()
    require(
        report.findtext("./{*}engine/{*}name") == "KoSIT Validator 1.6.3",
        "wrong engine",
    )
    require(
        report.findtext(".//{*}hashValue") == base64.b64encode(digest).decode(),
        "stale report",
    )
    scenario = report.findtext("./{*}scenarioMatched/{*}scenario/{*}name")
    syntax = "CII" if xml.stem.endswith("-Cii") else "UBL Invoice"
    require(
        scenario == f"EN16931 XRechnung ({syntax})", f"unexpected scenario {scenario}"
    )
    verdict = "reject" if expected else "accept"
    messages = [m.attrib for m in report.findall(".//{*}message")]
    require(
        report.find("./{*}assessment/{*}" + verdict) is not None
        and report.get("valid") == str(not expected).lower(),
        f"{xml.name} unexpected assessment {messages}",
    )
    require(
        {m["code"] for m in messages if m["level"] == "error"} == expected
        and all(
            m.get("xpathLocation")
            and m.get("level") in {"information", "warning", "error"}
            and m.get("code")
            for m in messages
        ),
        f"{xml.name} unexpected findings {messages}",
    )
    return {
        "file": xml.name,
        "sha256": digest.hex(),
        "scenario": scenario,
        "syntax": syntax,
        "assessment": verdict,
        "valid": report.get("valid"),
        "messages": messages,
    }


def main():
    j = java()
    CACHE.mkdir(parents=True, exist_ok=True)
    engine, config, peppol = inputs()
    work = Path(tempfile.mkdtemp(dir=CACHE))
    print("Evidence", work, flush=True)
    with zipfile.ZipFile(engine) as z:
        z.extractall(work)
    with zipfile.ZipFile(config) as z:
        z.extractall(work / "xr")
    with zipfile.ZipFile(peppol) as z:
        prepare(
            z.read("peppol-bis-invoice-3-3.1.0/rules/sch/PEPPOL-EN16931-UBL.sch"), work
        )
    result = execute(
        [
            j,
            "-cp",
            "libs/*",
            "net.sf.saxon.Transform",
            "-s:operands.xml",
            "-xsl:assertions.xsl",
        ],
        cwd=work,
        stdout=subprocess.PIPE,
        text=True,
    )
    (work / "peppol.txt").write_text(result.stdout)
    require(
        result.stdout.splitlines()
        == (HERE / "peppol.expected").read_text().splitlines(),
        "Peppol assertion drift",
    )
    # Keep the second package named billing outside release tool discovery.
    adapter = HERE / "target/adapter"
    adapter.mkdir(parents=True, exist_ok=True)
    (adapter / "Cargo.toml").write_bytes((HERE / "adapter.toml").read_bytes())
    execute(
        ["cargo", "test", "--locked"],
        cwd=HERE,
        env=dict(os.environ, VALIDATOR_OUTPUT=str(work)),
        timeout=300,
    )
    controls = {
        "gross-Ubl": {"BR-CO-15", "BR-CO-16"},
        "gross-Cii": {"BR-CO-15", "BR-CO-16"},
        "buyer-Ubl": {"BR-DE-15"},
    }
    cases = {
        p: controls.get(p.stem, set())
        for p in work.glob("*.xml")
        if p.stem.endswith(("-Cii", "-Ubl"))
    }
    require(
        len(cases) == 29 and controls.keys() <= {p.stem for p in cases},
        "missing fixtures or controls",
    )
    args = [
        j,
        "-cp",
        os.pathsep.join(["validator-1.6.3.jar", "libs/*"]),
        "de.kosit.validationtool.cmd.CommandLineApplication",
        "-s",
        "xr/scenarios.xml",
        "-r",
        work / "xr",
        "-o",
        work,
        *cases,
    ]
    with (work / "kosit.log").open("w") as log:
        proc = subprocess.run(
            args,
            check=False,
            cwd=work,
            stdout=log,
            stderr=subprocess.STDOUT,
            timeout=120,
        )
    require(
        proc.returncode == len(controls),
        f"expected mixed batch return code {len(controls)}, got {proc.returncode}",
    )
    summary = {
        "validator": "1.6.3",
        "configuration": "2026-08-31",
        "peppol": "3.1.0",
        "processor": "Saxon-HE 12.9",
        "cases": [check(p, ids) for p, ids in cases.items()],
    }
    (work / "results.json").write_text(json.dumps(summary, indent=2))
    print("26 accepted, 3 expected rejections. Peppol assertion results match.")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError, subprocess.SubprocessError, ET.ParseError) as e:
        raise SystemExit(f"Validator failed: {e}") from e
