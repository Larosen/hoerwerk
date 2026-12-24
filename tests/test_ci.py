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

    def test_the_image_is_clicked_through_in_the_same_parts(self):
        """The click-through tests run in parts, against the source and against the image: every part in both, and every
        test in one of them."""
        text = (WORKFLOWS / "docker.yml").read_text(encoding="utf-8")
        parts = [m for m in re.findall(r"(?s)\n      matrix:\n(.*?)\n    steps:\n", text) if "- part:" in m]
        self.assertEqual(len(parts), 2)
        self.assertEqual(*parts)
        tags = set(re.findall(r'tag: "(@\w+)"', (WORKFLOWS.parent.parent / "e2e" / "sweep.spec.ts").read_text(encoding="utf-8")))
        rest = re.search(r'args: --grep-invert "([^"]+)"', parts[0])
        self.assertEqual(set(rest[1].split("|")), tags, "a tag that no part leaves to another one, or that none runs")


if __name__ == "__main__":
    unittest.main()
