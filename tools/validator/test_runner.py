import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from run import check, execute, java, verify


class Runner(unittest.TestCase):
    def test_digest(self):
        with self.assertRaisesRegex(ValueError, "SHA-256"):
            verify(b"corrupt", "0" * 64)

    def test_java_missing(self):
        with (
            patch.dict(os.environ, JAVA="/nonexistent/bin/java"),
            self.assertRaisesRegex(ValueError, "JAVA_HOME"),
        ):
            java()

    def test_literal_arguments(self):
        arg = "a file; $HOME *"
        self.assertEqual(
            execute(
                [sys.executable, "-c", "import sys; print(sys.argv[1])", arg],
                capture_output=True,
                text=True,
            ).stdout.strip(),
            arg,
        )

    def test_timeout(self):
        with self.assertRaises(subprocess.TimeoutExpired):
            execute([sys.executable, "-c", "import time; time.sleep(10)"], timeout=0.1)

    def test_report_identity(self):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / "case-Ubl.xml"
            path.write_bytes(b"")
            with self.assertRaises(FileNotFoundError):
                check(path, {"expected"})
            report = path.with_name("case-Ubl-report.xml")
            body = """<report valid="false"><engine><name>KoSIT Validator 1.6.3</name></engine>
            <hashValue>47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=</hashValue>
            <scenarioMatched><scenario><name>EN16931 XRechnung (UBL Invoice)</name></scenario></scenarioMatched>
            <message code="expected" level="error" xpathLocation="/"/><assessment><reject/></assessment></report>"""
            report.write_text(body)
            check(path, {"expected"})
            with self.assertRaisesRegex(ValueError, "findings"):
                check(path, {"wrong"})
            report.write_text(body.replace("UBL Invoice", "CII"))
            with self.assertRaisesRegex(ValueError, "scenario"):
                check(path, {"expected"})
            path.write_text("changed")
            with self.assertRaisesRegex(ValueError, "stale"):
                check(path, {"expected"})
