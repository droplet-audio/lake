#!/usr/bin/env python3
"""Tests for feed.py, sign.py, version.py and collect.py: python3 scripts/release/test_release.py

The rollback test signs with a throwaway key through the real `tauri signer`
and checks the result with the `minisign` CLI when both are installed (CI);
it is skipped otherwise.
"""

from __future__ import annotations

import datetime as dt
import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
sys.path.insert(0, str(HERE))

import feed  # noqa: E402
import sign  # noqa: E402
import version  # noqa: E402

V = feed.parse_version


def fake_signer(message: str) -> str:
    return "SIG(" + message.replace("\n", "|") + ")"


def manifest(v: str) -> dict:
    return {
        "version": v,
        "notes": f"notes for {v}",
        "pub_date": "2026-12-20T00:00:00Z",
        "platforms": {"linux-x86_64-appimage": {"url": f"https://x.test/Lake_{v}_amd64.AppImage", "signature": "s"}},
    }


class Versions(unittest.TestCase):
    def test_semver_order(self):
        order = ["0.2.9", "0.3.0-alpha", "0.3.0-beta.1", "0.3.0-beta.2", "0.3.0-beta.10", "0.3.0-rc.1", "0.3.0", "0.3.1", "1.0.0"]
        self.assertEqual(sorted(reversed(order), key=V), order)
        self.assertEqual(V("v0.3.0"), V("0.3.0"))

    def test_rejects_non_versions(self):
        for bad in ["0.3", "0.3.0.1", "01.2.3", "latest", ""]:
            with self.assertRaises(feed.FeedError, msg=bad):
                V(bad)


class Manifest(unittest.TestCase):
    def setUp(self):
        self.dir = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.dir)

    def add(self, name, sig=True):
        (self.dir / name).write_bytes(b"x")
        if sig:
            (self.dir / (name + ".sig")).write_text(f"sig-of-{name}\n")

    def test_maps_every_platform(self):
        v = "0.3.0-beta.1"
        for n in [f"Lake_{v}_aarch64.app.tar.gz", f"Lake_{v}_x64.app.tar.gz", f"Lake_{v}_x64-setup.exe",
                  f"Lake_{v}_amd64.AppImage", f"Lake_{v}_amd64.deb", f"Lake_{v}_x86_64.rpm"]:
            self.add(n)
        self.add(f"Lake_{v}_aarch64.dmg", sig=False)
        m = feed.build_manifest(v, self.dir, "https://dl.test/v0.3.0-beta.1/", "- new", "2026-12-20T00:00:00Z")
        p = m["platforms"]
        self.assertEqual(sorted(p), sorted([
            "darwin-aarch64-app", "darwin-aarch64", "darwin-x86_64-app", "darwin-x86_64",
            "windows-x86_64-nsis", "linux-x86_64-appimage", "linux-x86_64-deb", "linux-x86_64-rpm",
        ]))
        self.assertEqual(p["darwin-x86_64-app"]["url"], f"https://dl.test/v0.3.0-beta.1/Lake_{v}_x64.app.tar.gz")
        self.assertEqual(p["linux-x86_64-deb"]["signature"], f"sig-of-Lake_{v}_amd64.deb")
        # no bare linux/windows key: a .deb install must never be handed an AppImage
        self.assertNotIn("linux-x86_64", p)
        self.assertNotIn("windows-x86_64", p)
        self.assertEqual(m["notes"], "- new")

    def test_refuses_mixups(self):
        self.add("Lake_0.3.0_amd64.AppImage")
        with self.assertRaises(feed.FeedError):
            feed.build_manifest("0.3.1", self.dir, "https://x", "", "")  # wrong version in the name
        self.add("Lake_0.3.0_mystery.bin")
        with self.assertRaises(feed.FeedError):
            feed.build_manifest("0.3.0", self.dir, "https://x", "", "")
        empty = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, empty)
        with self.assertRaises(feed.FeedError):
            feed.build_manifest("0.3.0", empty, "https://x", "", "")


class Channels(unittest.TestCase):
    def setUp(self):
        self.dir = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.dir)

    def feed(self):
        return feed.Feed(self.dir)

    def publish(self, v, **kw):
        f = self.feed()
        moved = f.publish(manifest(v), **kw)
        f.render()
        return moved

    def channel(self, c):
        p = self.dir / f"{c}.json"
        return json.loads(p.read_text()) if p.exists() else None

    def test_beta_gets_the_newest_and_stable_waits_for_promote(self):
        self.assertEqual(self.publish("0.1.0"), ["beta"])
        self.assertIsNone(self.channel("stable"))
        self.assertEqual(self.channel("beta")["version"], "0.1.0")
        self.assertEqual(self.channel("beta")["lake"], {"channel": "beta"})
        f = self.feed(); f.promote("0.1.0"); f.render()
        self.assertEqual(self.channel("stable")["version"], "0.1.0")
        self.publish("0.2.0-beta.1")
        self.assertEqual(self.channel("beta")["version"], "0.2.0-beta.1")
        self.assertEqual(self.channel("stable")["version"], "0.1.0")
        # an older publish does not move beta backwards
        self.assertEqual(self.publish("0.1.1"), [])
        self.assertEqual(self.channel("beta")["version"], "0.2.0-beta.1")
        # publishing the release moves beta; promoting it moves stable
        self.publish("0.2.0")
        self.assertEqual(self.channel("beta")["version"], "0.2.0")
        f = self.feed(); self.assertEqual(f.promote("0.2.0"), ["stable"]); f.render()
        self.assertEqual(self.channel("stable")["version"], "0.2.0")
        # beta pulled back below stable follows the next promote
        self.publish("0.2.1-beta.1")
        self.publish("0.2.1")
        f = self.feed(); f.pull("0.2.1"); f.render()
        self.assertEqual(self.channel("beta")["version"], "0.2.1-beta.1")
        self.publish("0.2.2")
        f = self.feed(); f.state["beta"]["current"] = "0.2.0"  # as if beta had been pulled to 0.2.0
        self.assertEqual(f.promote("0.2.2"), ["stable", "beta"])

    def test_promote_guards(self):
        self.publish("0.1.0")
        self.publish("0.2.0-beta.1")
        f = self.feed()
        with self.assertRaises(feed.FeedError):
            f.promote("0.2.0-beta.1")  # prerelease
        with self.assertRaises(feed.FeedError):
            f.promote("0.9.9")  # never published
        f.promote("0.1.0")
        self.assertEqual(f.promote("0.1.0"), [])  # already there: nothing moves, nothing fails
        f.publish(manifest("0.2.0"))
        f.promote("0.2.0")
        with self.assertRaises(feed.FeedError):
            f.promote("0.1.0")  # older: going back is pull or rollback, never promote
        self.assertEqual(f.current("stable"), "0.2.0")

    def test_republish_with_other_files_is_refused(self):
        self.publish("0.1.0")
        other = manifest("0.1.0"); other["notes"] = "changed"
        with self.assertRaises(feed.FeedError):
            self.feed().publish(other)
        self.publish("0.1.0")  # the same files again is fine

    def test_pull_falls_back_and_never_returns(self):
        for v in ["0.1.0", "0.2.0"]:
            self.publish(v)
            f = self.feed(); f.promote(v); f.render()
        f = self.feed()
        self.assertEqual(f.pull("0.2.0"), {"stable": "0.1.0", "beta": "0.1.0"})
        f.render()
        self.assertEqual(self.channel("stable")["version"], "0.1.0")
        self.assertNotIn("rollback", self.channel("stable")["lake"])
        f = self.feed()
        with self.assertRaises(feed.FeedError):
            f.promote("0.2.0")
        with self.assertRaises(feed.FeedError):
            f.publish(manifest("0.2.0"))

    def test_pull_of_the_only_version_empties_the_channel(self):
        self.publish("0.1.0")
        f = self.feed(); f.pull("0.1.0"); f.render()
        self.assertIsNone(self.channel("beta"))

    def test_rollback_signs_a_statement_that_matches_lake(self):
        for v in ["0.1.0", "0.2.0"]:
            self.publish(v)
            f = self.feed(); f.promote(v); f.render()
        now = dt.datetime(2027, 1, 1, 12, 30, 15, 999, tzinfo=dt.timezone.utc)
        f = self.feed(); f.rollback("0.2.0", fake_signer, 14, now); f.render()
        rb = self.channel("stable")["lake"]["rollback"]
        self.assertEqual(rb["to"], "0.1.0")
        self.assertEqual(rb["from"], ["0.2.0"])
        self.assertEqual(rb["expires"], "2027-01-15T12:30:15Z")
        self.assertEqual(
            rb["signature"],
            "SIG(lake-rollback v1|channel=stable|to=0.1.0|from=0.2.0|expires=2027-01-15T12:30:15Z|)",
        )
        self.assertEqual(self.channel("beta")["lake"]["rollback"]["channel"], "beta")
        # a second bad version on the same target is added to the same statement
        self.publish("0.2.1")
        f = self.feed(); f.promote("0.2.1"); f.render()
        self.assertNotIn("rollback", self.channel("stable")["lake"], "moving forward clears it")
        f = self.feed(); f.rollback("0.2.1", fake_signer, 14, now); f.render()
        self.assertEqual(self.channel("stable")["lake"]["rollback"]["from"], ["0.2.1"])

    def test_rollback_needs_somewhere_to_go(self):
        self.publish("0.1.0")
        with self.assertRaises(feed.FeedError):
            self.feed().rollback("0.1.0", fake_signer, 14, dt.datetime.now(dt.timezone.utc))

    def test_running_a_command_twice_changes_nothing_the_second_time(self):
        f = self.feed()
        for v in ["0.1.0", "0.2.0"]:
            f.publish(manifest(v))
            self.assertEqual(f.publish(manifest(v)), [], "published twice")
            f.promote(v)
            self.assertEqual(f.promote(v), [], "promoted twice")
        history = list(f.state["stable"]["history"])
        now = dt.datetime(2026, 12, 20, tzinfo=dt.timezone.utc)
        f.rollback("0.2.0", fake_signer, 14, now)
        statement = dict(f.state["stable"]["rollback"])
        self.assertEqual(f.rollback("0.2.0", fake_signer, 14, now), {}, "rolled back twice")
        self.assertEqual(f.state["stable"]["rollback"], statement, "the signed statement is not replaced")
        self.assertEqual(f.pull("0.2.0"), {}, "pulled twice")
        self.assertEqual(f.state["pulled"], ["0.2.0"])
        self.assertEqual(f.state["stable"]["history"], history + ["0.1.0"])
        # once the statement has expired, a second rollback has nothing to act on and says so
        with self.assertRaises(feed.FeedError):
            f.rollback("0.2.0", fake_signer, 14, now + dt.timedelta(days=15))

    def test_a_second_rollback_keeps_covering_the_first_bad_version(self):
        f = self.feed()
        for v in ["0.2.3", "0.2.4", "0.3.0"]:
            f.publish(manifest(v)); f.promote(v)
        now = dt.datetime(2026, 12, 20, tzinfo=dt.timezone.utc)
        f.rollback("0.3.0", fake_signer, 14, now)
        self.assertEqual(f.state["stable"]["rollback"]["to"], "0.2.4")
        # the version people were sent back to turns out bad as well
        f.rollback("0.2.4", fake_signer, 14, now)
        rb = f.state["stable"]["rollback"]
        self.assertEqual(rb["to"], "0.2.3")
        self.assertEqual(rb["from"], ["0.2.4", "0.3.0"], "people still on 0.3.0 are not left there")

    def test_pulling_the_rollback_target_voids_the_rollback(self):
        f = self.feed()
        for v in ["0.2.3", "0.2.4", "0.3.0"]:
            f.publish(manifest(v)); f.promote(v)
        f.rollback("0.3.0", fake_signer, 14, dt.datetime(2026, 12, 20, tzinfo=dt.timezone.utc))
        f.pull("0.2.4")
        self.assertEqual(f.current("stable"), "0.2.3")
        self.assertIsNone(f.state["stable"]["rollback"], "a statement for a pulled target is not served")

    def test_a_rollback_never_lives_long(self):
        f = self.feed()
        for v in ["0.1.0", "0.2.0"]:
            f.publish(manifest(v)); f.promote(v)
        now = dt.datetime(2026, 12, 20, tzinfo=dt.timezone.utc)
        for days in (0, -1, 31, 3650):
            with self.assertRaisesRegex(feed.FeedError, "1 to 30 days"):
                f.rollback("0.2.0", fake_signer, days, now)
        self.assertEqual(f.current("stable"), "0.2.0", "a refused rollback moves nothing")
        self.assertEqual(f.state["pulled"], [])
        f.rollback("0.2.0", fake_signer, 30, now)
        self.assertEqual(f.state["stable"]["rollback"]["expires"], "2027-01-19T00:00:00Z")

    def test_command_line_round_trip(self):
        m = self.dir / "m.json"
        m.write_text(json.dumps(manifest("0.1.0")))
        self.assertEqual(feed.main(["publish", "--feed", str(self.dir), str(m)]), 0)
        self.assertEqual(feed.main(["promote", "--feed", str(self.dir), "0.1.0"]), 0)
        before = (self.dir / "stable.json").read_bytes()
        self.assertEqual(feed.main(["promote", "--feed", str(self.dir), "0.1.0"]), 0, "run twice")
        self.assertEqual((self.dir / "stable.json").read_bytes(), before)
        self.assertEqual(feed.main(["promote", "--feed", str(self.dir), "0.9.9"]), 1, "never published")
        self.assertEqual(feed.main(["rollback", "--feed", str(self.dir), "--days", "400", "0.1.0"]), 1)
        self.assertEqual((self.dir / "stable.json").read_bytes(), before, "a refused command writes nothing")
        self.assertEqual(feed.main(["status", "--feed", str(self.dir)]), 0)


@unittest.skipUnless(
    shutil.which("minisign") and (ROOT / "apps/desktop/node_modules/.bin/tauri").exists(),
    "needs minisign and the app's Tauri CLI (pnpm install)",
)
class RealSignatures(unittest.TestCase):
    def test_rollback_signed_by_tauri_verifies_with_minisign_and_matches_rust_fixture(self):
        d = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, d)
        tauri = str(ROOT / "apps/desktop/node_modules/.bin/tauri")
        subprocess.run([tauri, "signer", "generate", "--ci", "-p", "", "-w", str(d / "k.key")],
                       check=True, capture_output=True)
        signer = feed.tauri_signer(f"{tauri} signer sign -f {d / 'k.key'} -p ''")
        f = feed.Feed(d / "feed")
        (d / "feed").mkdir()
        for v in ["0.1.0", "0.2.0"]:
            f.publish(manifest(v)); f.promote(v)
        f.rollback("0.2.0", signer, 14, dt.datetime.now(dt.timezone.utc))
        f.render()
        import base64
        (d / "lake.pub").write_bytes(base64.b64decode((d / "k.key.pub").read_text()))
        self.assertEqual(feed.verify_rollbacks(f, d / "lake.pub"), 2)
        # a tampered statement must fail
        f.state["stable"]["rollback"]["from"] = ["0.2.0", "0.1.5"]
        with self.assertRaises(feed.FeedError):
            feed.verify_rollbacks(f, d / "lake.pub")

    def test_rust_fixture_is_what_feed_py_signs(self):
        # the Rust tests check this statement; feed.py must produce the same text for it
        fx = json.loads((ROOT / "apps/desktop/src-tauri/src/updates/testdata/rollback-statement.json").read_text())
        self.assertEqual(
            feed.statement_message(fx),
            "lake-rollback v1\nchannel=stable\nto=0.2.4\nfrom=0.3.0\nexpires=2027-01-15T00:00:00Z\n",
        )
        import base64
        d = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, d)
        pub = ROOT / "apps/desktop/src-tauri/src/updates/testdata/test-key.pub"
        (d / "k.pub").write_bytes(base64.b64decode(pub.read_text()))
        (d / "m").write_bytes(feed.statement_message(fx).encode())
        (d / "m.sig").write_bytes(base64.b64decode(fx["signature"]))
        r = subprocess.run(["minisign", "-Vq", "-p", str(d / "k.pub"), "-m", str(d / "m"), "-x", str(d / "m.sig")])
        self.assertEqual(r.returncode, 0)


class Changelog(unittest.TestCase):
    def setUp(self):
        self.dir = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.dir)
        self.cargo = self.dir / "Cargo.toml"
        self.log = self.dir / "CHANGELOG.md"
        self.cargo.write_text('[workspace]\nmembers = []\n\n[workspace.package]\nversion = "0.1.0"\nedition = "2021"\n\n[profile.release]\nlto = "thin"\n')
        self.log.write_text("# Changelog\n\nIntro.\n\n## Unreleased\n\n- New thing.\n- Fixed thing.\n\n## 0.1.0 (2026-12-01)\n\n- First.\n")
        self._saved = (version.CARGO, version.CHANGELOG)
        version.CARGO, version.CHANGELOG = self.cargo, self.log

    def tearDown(self):
        version.CARGO, version.CHANGELOG = self._saved

    def test_bump_moves_notes_and_sets_version(self):
        version.bump("0.2.0", today="2026-12-21")
        self.assertEqual(version.current(), "0.2.0")
        self.assertIn('lto = "thin"', self.cargo.read_text())
        text = self.log.read_text()
        self.assertIn("## Unreleased\n\n## 0.2.0 (2026-12-21)\n\n- New thing.\n- Fixed thing.\n\n## 0.1.0", text)
        self.assertEqual(version.notes("0.2.0"), "- New thing.\n- Fixed thing.")
        self.assertEqual(version.notes("v0.1.0"), "- First.")
        version.check("v0.2.0")

    def test_bump_guards(self):
        with self.assertRaises(feed.FeedError):
            version.bump("0.1.0")  # not newer
        with self.assertRaises(feed.FeedError):
            version.bump("0.0.9")
        version.bump("0.2.0", today="2026-12-21")
        with self.assertRaises(feed.FeedError):
            version.bump("0.3.0")  # Unreleased is empty now

    def test_check_catches_a_wrong_tag(self):
        with self.assertRaises(feed.FeedError):
            version.check("v0.2.0")
        with self.assertRaises(feed.FeedError):
            version.check("0.1.0")
        version.check("v0.1.0")


class Collect(unittest.TestCase):
    def test_linux_names(self):
        d = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, d)
        b = d / "target/x86_64-unknown-linux-gnu/release/bundle"
        files = {
            "appimage/Lake_0.3.0-beta.1_amd64.AppImage": True,
            "deb/Lake_0.3.0-beta.1_amd64.deb": True,
            "rpm/Lake-0.3.0~beta.1-1.x86_64.rpm": True,
        }
        for rel in files:
            p = b / rel
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_bytes(b"x")
        out = d / "dist"
        cmd = [sys.executable, str(HERE / "collect.py"), "--version", "0.3.0-beta.1",
               "--target", "x86_64-unknown-linux-gnu", "--root", str(d / "target"), "--out", str(out)]
        r = subprocess.run(cmd, capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr)
        names = ["Lake_0.3.0-beta.1_amd64.AppImage", "Lake_0.3.0-beta.1_amd64.deb", "Lake_0.3.0-beta.1_x86_64.rpm"]
        self.assertEqual(sorted(p.name for p in out.iterdir()), sorted(names))
        # sign.py finds every one of them to sign, and feed.py understands them once signed
        self.assertEqual([p.name for p in sign.installers(out)], sorted(names))
        for n in names:
            (out / (n + ".sig")).write_text("sig")
        m = feed.build_manifest("0.3.0-beta.1", out, "https://x", "", "")
        self.assertEqual(sorted(m["platforms"]), ["linux-x86_64-appimage", "linux-x86_64-deb", "linux-x86_64-rpm"])

        # a signature beside a built installer did not come from sign.py: refused
        Path(str(b / "deb/Lake_0.3.0-beta.1_amd64.deb") + ".sig").write_text("who made this?")
        r = subprocess.run(cmd, capture_output=True, text=True)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("unknown origin", r.stderr)


TAURI = ROOT / "apps/desktop/node_modules/.bin/tauri"


@unittest.skipUnless(shutil.which("minisign") and TAURI.exists(), "needs minisign and the app's Tauri CLI (pnpm install)")
class Signing(unittest.TestCase):
    """sign.py with the real Tauri signer, checked by the real minisign."""

    def setUp(self):
        self.d = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.d)
        self.dist = self.d / "dist"
        self.dist.mkdir()
        for name in ["Lake_0.3.0_amd64.AppImage", "Lake_0.3.0_x64-setup.exe", "Lake_0.3.0_aarch64.app.tar.gz"]:
            (self.dist / name).write_bytes(os.urandom(4096))
        (self.dist / "Lake_0.3.0_aarch64.dmg").write_bytes(b"not an updater file")
        self.key, self.pub = self.keypair("release")
        self.cmd = f"{TAURI} signer sign -f {self.key} -p ''"

    def keypair(self, name: str) -> tuple[Path, str]:
        key = self.d / f"{name}.key"
        subprocess.run([str(TAURI), "signer", "generate", "--ci", "-p", "", "-w", str(key)], check=True, capture_output=True)
        return key, Path(str(key) + ".pub").read_text().strip()

    def test_signs_every_installer_and_binds_the_version(self):
        signed = sign.sign(self.dist, "0.3.0", self.cmd)
        self.assertEqual(sorted(p.name for p in signed), [
            "Lake_0.3.0_aarch64.app.tar.gz.sig", "Lake_0.3.0_amd64.AppImage.sig", "Lake_0.3.0_x64-setup.exe.sig"])
        self.assertFalse((self.dist / "Lake_0.3.0_aarch64.dmg.sig").exists(), "a .dmg is not an update")
        self.assertEqual(sign.verify(self.dist, "0.3.0", self.pub, at_least=3), 3)
        import base64
        text = base64.b64decode(signed[0].read_text()).decode()
        self.assertEqual(sign.trusted_fields(text)["version"], "0.3.0")
        # signing again (a re-run of the job) leaves a release that still verifies
        sign.sign(self.dist, "0.3.0", self.cmd)
        self.assertEqual(sign.verify(self.dist, "0.3.0", self.pub), 3)
        # and the manifest carries exactly these signatures
        m = feed.build_manifest("0.3.0", self.dist, "https://x", "", "")
        self.assertEqual(m["platforms"]["linux-x86_64-appimage"]["signature"],
                         (self.dist / "Lake_0.3.0_amd64.AppImage.sig").read_text().strip())

    def test_verify_refuses_everything_that_is_off(self):
        sign.sign(self.dist, "0.3.0", self.cmd)
        with self.assertRaisesRegex(feed.FeedError, "signed for version 0.3.0, not 0.3.1"):
            sign.verify(self.dist, "0.3.1", self.pub)
        with self.assertRaisesRegex(feed.FeedError, "at least 6"):
            sign.verify(self.dist, "0.3.0", self.pub, at_least=6)
        # the key Lake does not trust (for one, the packaging key a build signs with)
        _, other_pub = self.keypair("packaging")
        with self.assertRaisesRegex(feed.FeedError, "does not match the release key"):
            sign.verify(self.dist, "0.3.0", other_pub)
        # one byte of an installer changed after signing
        exe = self.dist / "Lake_0.3.0_x64-setup.exe"
        good = exe.read_bytes()
        exe.write_bytes(bytes([good[0] ^ 1]) + good[1:])
        with self.assertRaisesRegex(feed.FeedError, "does not match the release key"):
            sign.verify(self.dist, "0.3.0", self.pub)
        exe.write_bytes(good)
        # an installer nobody signed
        (self.dist / "Lake_0.3.0_amd64.deb").write_bytes(b"deb")
        with self.assertRaisesRegex(feed.FeedError, "no signature for Lake_0.3.0_amd64.deb"):
            sign.verify(self.dist, "0.3.0", self.pub)
        (self.dist / "Lake_0.3.0_amd64.deb").unlink()
        # a signature whose installer is gone
        (self.dist / "Lake_0.3.0_arm64.deb.sig").write_text("x")
        with self.assertRaisesRegex(feed.FeedError, "without its installer"):
            sign.verify(self.dist, "0.3.0", self.pub)
        (self.dist / "Lake_0.3.0_arm64.deb.sig").unlink()
        self.assertEqual(sign.verify(self.dist, "0.3.0", self.pub), 3)

    def test_a_signature_without_a_version_is_refused(self):
        # what `tauri signer sign` writes when nobody passes --app-version
        f = self.dist / "Lake_0.3.0_amd64.AppImage"
        sign.sign(self.dist, "0.3.0", self.cmd)
        subprocess.run([str(TAURI), "signer", "sign", "-f", str(self.key), "-p", "", str(f)], check=True, capture_output=True)
        with self.assertRaisesRegex(feed.FeedError, r"signed for version \(none\), not 0.3.0"):
            sign.verify(self.dist, "0.3.0", self.pub)

    def test_sign_refuses_a_wrong_version_and_replaces_foreign_signatures(self):
        with self.assertRaisesRegex(feed.FeedError, "does not carry the version 0.4.0"):
            sign.sign(self.dist, "0.4.0", self.cmd)
        self.assertEqual(list(self.dist.glob("*.sig")), [], "nothing was signed")
        stale = self.dist / "Lake_0.3.0_amd64.AppImage.sig"
        stale.write_text("left by something else")
        sign.sign(self.dist, "0.3.0", self.cmd)
        self.assertNotEqual(stale.read_text(), "left by something else")
        with self.assertRaisesRegex(feed.FeedError, "signing .* failed"):
            sign.sign(self.dist, "0.3.0", f"{TAURI} signer sign -f {self.d / 'missing.key'} -p ''")


if __name__ == "__main__":
    unittest.main(verbosity=2)
