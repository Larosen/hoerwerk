"""The CI's own rules: no job may run for hours, and packages come through the script that knows a slow mirror."""
import pathlib
import re
import unittest

WORKFLOWS = pathlib.Path(__file__).resolve().parent.parent / ".github" / "workflows"


class CiTest(unittest.TestCase):
    def test_every_job_has_a_time_limit(self):
        for path in sorted(WORKFLOWS.glob("*.yml")):
            jobs = path.read_text(encoding="utf-8").split("\njobs:\n", 1)[1]
            parts = re.split(r"^  ([\w-]+):\n", jobs, flags=re.M)[1:]
            self.assertTrue(parts, path.name)
            for name, body in zip(parts[::2], parts[1::2]):
                self.assertRegex(body, r"(?m)^    timeout-minutes: \d+$", f"{path.name}: {name}")

    def test_packages_come_through_the_script(self):
        for path in sorted(WORKFLOWS.glob("*.yml")):
            self.assertNotIn("apt-get install", path.read_text(encoding="utf-8"), path.name)


if __name__ == "__main__":
    unittest.main()
