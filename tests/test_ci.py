"""The CI's own rules: no job may run for hours, and packages come through the script that knows a slow mirror."""
import pathlib
import re
import subprocess
import tempfile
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

    def test_a_released_version_keeps_its_image(self):
        """release-version.sh: only the program that was released may be called "1.0.1"."""
        script = WORKFLOWS.parent / "scripts" / "release-version.sh"
        with tempfile.TemporaryDirectory() as tmp:
            origin, work = pathlib.Path(tmp, "origin"), pathlib.Path(tmp, "work")

            def git(*args: str, at: pathlib.Path = work) -> None:
                subprocess.run(["git", "-c", "user.name=T", "-c", "user.email=t@example.org", "-c", "commit.gpgsign=false", *args], cwd=at, check=True,
                               capture_output=True)

            def commit(path: str, text: str) -> None:
                file = work / path
                file.parent.mkdir(parents=True, exist_ok=True)
                file.write_text(text, encoding="utf-8")
                git("add", "-A")
                git("commit", "-m", path)
                git("push", "origin", "HEAD:main")

            def asked() -> dict:
                done = subprocess.run([str(script)], cwd=work, check=True, capture_output=True, text=True)
                return dict(line.split("=", 1) for line in done.stdout.split())
            origin.mkdir()
            git("init", "--bare", at=origin)
            git("clone", str(origin), str(work), at=pathlib.Path(tmp))
            commit("rust/hoerwerk/Cargo.toml", '[package]\nversion = "1.0.1"\n')
            self.assertEqual(asked(), {"version": "1.0.1", "own": "true"})        # not released yet
            git("push", "origin", "HEAD:refs/tags/v1.0.1")
            commit("docs/guide.md", "only words")
            self.assertEqual(asked()["own"], "true")                              # the weekly rebuild renews it
            commit("static/style.css", "a {}")
            self.assertEqual(asked()["own"], "false")                             # that is not 1.0.1 any more
            commit("rust/hoerwerk/Cargo.toml", '[package]\nversion = "1.0.2"\n')
            self.assertEqual(asked(), {"version": "1.0.2", "own": "true"})
            git("remote", "set-url", "origin", str(origin) + ".away")
            with self.assertRaises(subprocess.CalledProcessError):                # not knowing is no answer
                asked()


if __name__ == "__main__":
    unittest.main()
