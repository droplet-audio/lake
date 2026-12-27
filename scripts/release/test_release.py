#!/usr/bin/env python3
"""Tests for feed.py, sign.py, version.py and collect.py: python3 scripts/release/test_release.py

The rollback test signs with a throwaway key through the real `tauri signer`
and checks the result with the `minisign` CLI when both are installed (CI);
it is skipped otherwise.
"""

from __future__ import annotations

import base64
import datetime as dt
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import textwrap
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

    def test_next_version(self):
        def after(now: str, kind: str) -> str:
            self.cargo.write_text(f'[workspace.package]\nversion = "{now}"\n')
            return version.next_version(kind)
        self.assertEqual([after("0.1.2", k) for k in ("patch", "minor", "major")], ["0.1.3", "0.2.0", "1.0.0"])
        # a prerelease is followed by the release it was leading up to
        self.assertEqual([after("0.3.0-beta.1", k) for k in ("patch", "minor", "major")], ["0.3.0", "0.3.0", "1.0.0"])
        self.assertEqual([after("0.3.1-beta.1", k) for k in ("patch", "minor")], ["0.3.1", "0.4.0"])
        self.assertEqual(after("1.0.0-rc.1", "major"), "1.0.0")
        for now in ("0.1.2", "0.3.0-beta.1", "1.0.0-rc.1"):
            for kind in ("patch", "minor", "major"):
                self.assertGreater(feed.parse_version(after(now, kind)), feed.parse_version(now))
        with self.assertRaises(feed.FeedError):
            version.next_version("huge")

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

    def test_manifest_must_offer_exactly_what_was_signed(self):
        sign.sign(self.dist, "0.3.0", self.cmd)
        mf = self.dist / "release.json"
        good = feed.build_manifest("0.3.0", self.dist, "https://x/v0.3.0", "", "")
        mf.write_text(json.dumps(good))
        self.assertEqual(sign.check_manifest(self.dist, "0.3.0", mf), 3)
        with self.assertRaisesRegex(feed.FeedError, "is for version 0.3.0, not 0.3.1"):
            sign.check_manifest(self.dist, "0.3.1", mf)
        # a signature swapped in the manifest after signing
        bad = json.loads(json.dumps(good))
        bad["platforms"]["windows-x86_64-nsis"]["signature"] = good["platforms"]["linux-x86_64-appimage"]["signature"]
        mf.write_text(json.dumps(bad))
        with self.assertRaisesRegex(feed.FeedError, "different signature for Lake_0.3.0_x64-setup.exe"):
            sign.check_manifest(self.dist, "0.3.0", mf)
        # a platform dropped from, or added to, the manifest
        bad = json.loads(json.dumps(good))
        del bad["platforms"]["windows-x86_64-nsis"]
        mf.write_text(json.dumps(bad))
        with self.assertRaisesRegex(feed.FeedError, "present but not offered: Lake_0.3.0_x64-setup.exe"):
            sign.check_manifest(self.dist, "0.3.0", mf)
        mf.write_text(json.dumps(good))
        (self.dist / "Lake_0.3.0_x64-setup.exe").unlink()
        (self.dist / "Lake_0.3.0_x64-setup.exe.sig").unlink()
        with self.assertRaisesRegex(feed.FeedError, "offered but missing: Lake_0.3.0_x64-setup.exe"):
            sign.check_manifest(self.dist, "0.3.0", mf)
        mf.write_text("[]")
        with self.assertRaisesRegex(feed.FeedError, "not an update manifest"):
            sign.check_manifest(self.dist, "0.3.0", mf)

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



GH_STUB = r"""#!/usr/bin/env python3
# A stand-in for GitHub's `gh`, for setup.sh: state is files in $GH_STATE.
import os, sys
from pathlib import Path
S = Path(os.environ["GH_STATE"]); a = sys.argv[1:]
with (S / "calls").open("a") as f: f.write(" ".join(a) + "\n")
def lines(n): return (S / n).read_text().splitlines() if (S / n).exists() else []
def put(n, ls): (S / n).write_text("".join(l + "\n" for l in ls))
def opt(flag): return a[a.index(flag) + 1] if flag in a else None
if (S / "down").exists() and a[:2] in (["secret", "list"], ["variable", "list"]): sys.exit(1)
if a[:2] in (["auth", "status"], ["repo", "view"]): sys.exit(0)
store = "secrets-env" if opt("-e") else "secrets-repo"
if a[:2] == ["secret", "list"]: print("\n".join(lines(store)))
elif a[:2] == ["secret", "set"]:
    (S / f"{store}.{a[2]}").write_text(sys.stdin.read()); put(store, sorted(set(lines(store)) | {a[2]}))
elif a[:2] == ["secret", "delete"]: put(store, [l for l in lines(store) if l != a[2]])
elif a[:2] == ["variable", "list"]: print("\n".join(lines("vars")))
elif a[:2] == ["variable", "set"]:
    put("vars", [l for l in lines("vars") if not l.startswith(a[2] + "=")] + [f"{a[2]}={opt('--body')}"])
elif a[:2] == ["variable", "delete"]: put("vars", [l for l in lines("vars") if not l.startswith(a[2] + "=")])
elif a[0] == "api":
    path = next(x for x in a[1:] if x.startswith(("repos/", "user")))
    method = opt("-X") or "GET"
    if path == "user": print(42)
    elif path.split("?")[0].split("/")[3:4] in (["keys"], ["rulesets"]) or path.count("/") == 2:
        import json, subprocess
        def load(n): return json.loads((S / n).read_text()) if (S / n).exists() else []
        def out(v):
            if opt("--jq"): sys.stdout.write(subprocess.run(["jq", "-r", opt("--jq")], input=json.dumps(v), capture_output=True, text=True, check=True).stdout)
            else: print(json.dumps(v))
        parts = path.split("?")[0].split("/")
        f = dict(x.split("=", 1) for x in a if "=" in x and not x.startswith("repos/") and not x.startswith("."))
        if len(parts) == 3: out({"permissions": {"admin": not (S / "not-admin").exists()}})
        elif parts[3] == "keys":
            keys = load("keys.json")
            if method == "POST":
                if (S / "no-deploy-keys").exists(): sys.exit(1)
                keys.append({"id": 100 + len(lines("calls")), "title": f["title"], "key": f["key"], "read_only": f["read_only"] != "false"})
            elif method == "DELETE": keys = [k for k in keys if str(k["id"]) != parts[4]]
            else: out(keys)
            (S / "keys.json").write_text(json.dumps(keys))
        else:
            sets = load("rulesets.json")
            if method == "PUT":
                new = json.loads(sys.stdin.read())
                assert set(new) == {"name", "target", "enforcement", "conditions", "rules", "bypass_actors"}, sorted(new)
                sets = [dict(new, id=r["id"]) if str(r["id"]) == parts[4] else r for r in sets]
                (S / "rulesets.json").write_text(json.dumps(sets))
            elif len(parts) == 5: out(next(r for r in sets if str(r["id"]) == parts[4]))
            else: out(sets)
    elif path.endswith("/deployment-branch-policies"):
        if method == "POST":
            f = dict(x.split("=", 1) for x in a if "=" in x and not x.startswith("repos/"))
            put("policies", lines("policies") + [f"{f['type']}:{f['name']}"])
        else: print("\n".join(lines("policies")))
    elif "/environments/" in path:
        if method == "PUT":
            (S / "env").touch()
            if any(x.startswith("reviewers") for x in a): (S / "reviewers").write_text(" ".join(a))
        elif not (S / "env").exists(): sys.exit(1)
    else: sys.exit(f"gh stub: unexpected api call {a}")
else: sys.exit(f"gh stub: unexpected call {a}")
"""


class Setup(unittest.TestCase):
    """setup.sh against a stand-in GitHub, with the real Tauri signer."""

    def setUp(self):
        self.d = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.d)
        self.state = self.d / "github"
        self.home = self.d / "home"
        bin_ = self.d / "bin"
        for p in (self.state, self.home, bin_):
            p.mkdir()
        (bin_ / "gh").write_text(GH_STUB)
        # `npx --yes @tauri-apps/cli@<version> ...` is the app's own (same version) CLI here
        (bin_ / "npx").write_text(f'#!/bin/sh\nshift 2\nexec "{TAURI}" "$@"\n')
        # keep the test off the Keychain on a Mac
        (bin_ / "uname").write_text("#!/bin/sh\necho Linux\n")
        for f in bin_.iterdir():
            f.chmod(0o755)
        self.env = {
            "PATH": f"{bin_}:{os.environ['PATH']}", "HOME": str(self.home), "GH_STATE": str(self.state),
            "USER": "tester", "LAKE_REPO": "someone/lake",
        }
        self.keys = self.home / "Lake-release-keys"

    def run_setup(self, *args, **env):
        return subprocess.run(["bash", str(HERE / "setup.sh"), *args], env={**self.env, **env}, capture_output=True, text=True)

    def gh(self, name: str) -> list[str]:
        f = self.state / name
        return f.read_text().splitlines() if f.exists() else []

    def changed_github(self) -> bool:
        calls = self.gh("calls")
        return any(c.split()[:2] in (["secret", "set"], ["secret", "delete"], ["variable", "set"]) or "-X" in c.split() for c in calls)

    def test_first_run_then_again_changes_no_key(self):
        r = self.run_setup()
        self.assertEqual(r.returncode, 0, r.stderr)
        key = (self.keys / "lake-updater.key").read_text()
        pub = (self.keys / "lake-updater.key.pub").read_text().strip()
        self.assertNotIn(key.strip(), r.stdout + r.stderr, "the private key is never printed")
        self.assertEqual(oct((self.keys).stat().st_mode & 0o777), "0o700")
        self.assertEqual(oct((self.keys / "lake-updater.key").stat().st_mode & 0o777), "0o600")
        # the key is in the environment only, never repository-wide
        self.assertEqual(self.gh("secrets-env"), ["TAURI_SIGNING_PRIVATE_KEY", "TAURI_SIGNING_PRIVATE_KEY_PASSWORD"])
        self.assertEqual(self.gh("secrets-repo"), [])
        self.assertEqual((self.state / "secrets-env.TAURI_SIGNING_PRIVATE_KEY").read_text(), key)
        self.assertEqual((self.state / "secrets-env.TAURI_SIGNING_PRIVATE_KEY_PASSWORD").read_text(),
                         (self.keys / "lake-updater.password").read_text())
        self.assertEqual(sorted(self.gh("policies")), ["branch:main", "tag:v*"])
        self.assertTrue((self.state / "reviewers").exists(), "signing runs wait for an approval")
        v = dict(l.split("=", 1) for l in self.gh("vars"))
        self.assertEqual(v["LAKE_UPDATER_PUBKEY"], pub)
        self.assertEqual(
            v["LAKE_UPDATE_URL"],
            "https://github.com/someone/lake/releases/download/feed/{channel}.json"
            "?v={{current_version}}&os={{target}}&arch={{arch}}&kind={{bundle_type}}")
        # the stored key and password sign, and the stored public key verifies it
        (self.d / "f").write_bytes(b"x")
        subprocess.run([str(TAURI), "signer", "sign", "-f", str(self.keys / "lake-updater.key"), str(self.d / "f")],
                       env={**os.environ, "TAURI_SIGNING_PRIVATE_KEY_PASSWORD": (self.keys / "lake-updater.password").read_text()},
                       check=True, capture_output=True)

        # again: the same key, the same settings, no duplicate rules
        r = self.run_setup()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual((self.keys / "lake-updater.key").read_text(), key)
        self.assertEqual((self.state / "secrets-env.TAURI_SIGNING_PRIVATE_KEY").read_text(), key)
        self.assertEqual(sorted(self.gh("policies")), ["branch:main", "tag:v*"])
        self.assertEqual(dict(l.split("=", 1) for l in self.gh("vars")), v)

    def test_an_interrupted_first_run_is_finished_with_the_same_key(self):
        self.assertEqual(self.run_setup().returncode, 0)
        key = (self.keys / "lake-updater.key").read_text()
        shutil.rmtree(self.state)   # GitHub never got anything
        self.state.mkdir()
        r = self.run_setup()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual((self.state / "secrets-env.TAURI_SIGNING_PRIVATE_KEY").read_text(), key)

    def test_refuses_when_github_cannot_be_read(self):
        (self.state / "down").touch()
        r = self.run_setup()
        self.assertEqual(r.returncode, 1)
        self.assertIn("Nothing was changed", r.stderr)
        self.assertFalse((self.keys / "lake-updater.key").exists(), "no key is made on a guess")
        self.assertFalse(self.changed_github())

    def test_refuses_a_second_key(self):
        self.assertEqual(self.run_setup().returncode, 0)
        key_on_github = (self.state / "secrets-env.TAURI_SIGNING_PRIVATE_KEY").read_text()
        (self.state / "calls").unlink()
        # another Mac: no local key
        shutil.rmtree(self.keys)
        r = self.run_setup()
        self.assertEqual(r.returncode, 1)
        self.assertIn("already has an updater key", r.stderr)
        self.assertFalse(self.changed_github())
        # a Mac holding some other key
        self.keys.mkdir(exist_ok=True)
        subprocess.run([str(TAURI), "signer", "generate", "--ci", "-p", "pw", "-w", str(self.keys / "lake-updater.key")],
                       check=True, capture_output=True)
        (self.keys / "lake-updater.password").write_text("pw")
        r = self.run_setup()
        self.assertEqual(r.returncode, 1)
        self.assertIn("different updater key", r.stderr)
        self.assertFalse(self.changed_github())
        self.assertEqual((self.state / "secrets-env.TAURI_SIGNING_PRIVATE_KEY").read_text(), key_on_github)
        # --rotate is the only way, and it keeps the old files
        r = self.run_setup("--rotate")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertNotEqual((self.state / "secrets-env.TAURI_SIGNING_PRIVATE_KEY").read_text(), key_on_github)
        self.assertEqual(len(list(self.keys.glob("lake-updater.key.replaced-*"))), 1)

    def test_refuses_a_key_whose_password_is_wrong(self):
        self.keys.mkdir()
        subprocess.run([str(TAURI), "signer", "generate", "--ci", "-p", "right", "-w", str(self.keys / "lake-updater.key")],
                       check=True, capture_output=True)
        (self.keys / "lake-updater.password").write_text("wrong")
        r = self.run_setup()
        self.assertEqual(r.returncode, 1)
        self.assertIn("does not sign with its password", r.stderr)
        self.assertFalse(self.changed_github())

    def test_moves_a_repository_wide_key_into_the_environment(self):
        self.assertEqual(self.run_setup().returncode, 0)
        # as an earlier version of this script could leave it
        (self.state / "secrets-repo").write_text("TAURI_SIGNING_PRIVATE_KEY\nTAURI_SIGNING_PRIVATE_KEY_PASSWORD\n")
        (self.state / "vars").write_text((self.state / "vars").read_text() + "LAKE_RELEASE_ENVIRONMENT=\n")
        r = self.run_setup()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.gh("secrets-repo"), [])
        self.assertNotIn("LAKE_RELEASE_ENVIRONMENT", (self.state / "vars").read_text())

    def test_bad_settings_stop_before_anything_happens(self):
        for env in ({"LAKE_UPDATE_URL": "http://example.com/{channel}.json"},
                    {"LAKE_UPDATE_URL": "https://example.com/feed.json"},
                    {"LAKE_UPDATE_CONSENT": "yes"}):
            r = self.run_setup(**env)
            self.assertEqual(r.returncode, 1, env)
            self.assertFalse((self.state / "calls").exists(), env)

    def test_the_signer_is_the_locked_one(self):
        lock = (ROOT / "apps/desktop/pnpm-lock.yaml").read_text()
        import re
        locked = re.search(r"'@tauri-apps/cli@(\d+\.\d+\.\d+)'", lock).group(1)
        self.assertIn(f'TAURI_CLI="@tauri-apps/cli@{locked}"', (HERE / "setup.sh").read_text())


MAC_STUBS = {
    # install-macos.sh off a Mac: the same script, with stand-ins for what only macOS has
    "uname": '#!/bin/sh\ncase "$1" in -m) echo "${FAKE_ARCH:-arm64}";; *) echo Darwin;; esac\n',
    "defaults": r"""#!/usr/bin/env python3
import os, re, sys
from pathlib import Path
a = sys.argv[1:]; S = Path(os.environ["MAC_STATE"])
if a[:3] == ["read", "com.apple.dock", "persistent-apps"]:
    print((S / "dock").read_text() if (S / "dock").exists() else "(\n)")
elif a[:3] == ["write", "com.apple.dock", "persistent-apps"]:
    with (S / "dock").open("a") as f: f.write(a[4] + "\n")
elif a[0] == "read":
    m = re.search(r"<key>%s</key>\s*<string>([^<]*)</string>" % re.escape(a[2]), Path(a[1]).read_text())
    if not m: sys.exit(1)
    print(m.group(1))
else: sys.exit(f"defaults stub: unexpected {a}")
""",
    "open": '#!/bin/sh\necho "$1" >> "$MAC_STATE/opened"\n',
    "killall": '#!/bin/sh\necho "$1" >> "$MAC_STATE/killed"\n',
    "xattr": "#!/bin/sh\nexit 0\n",
}


def fake_lake_app(folder: Path, version: str, identifier: str = "audio.droplet.lake", executable: str = "Lake") -> Path:
    """A Lake.app with what the installer looks at; its program prints its version."""
    app = folder / "Lake.app"
    (app / "Contents" / "MacOS").mkdir(parents=True)
    (app / "Contents" / "Info.plist").write_text(
        '<?xml version="1.0" encoding="UTF-8"?>\n'
        '<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">\n'
        '<plist version="1.0"><dict>\n'
        f"<key>CFBundleIdentifier</key><string>{identifier}</string>\n"
        f"<key>CFBundleShortVersionString</key><string>{version}</string>\n"
        f"<key>CFBundleExecutable</key><string>{executable}</string>\n"
        "</dict></plist>\n"
    )
    exe = app / "Contents" / "MacOS" / executable
    exe.write_text(f"#!/bin/sh\necho {version}\n")
    exe.chmod(0o755)
    return app


class MacInstaller(unittest.TestCase):
    """install-macos.sh against a feed written by feed.py and served from this computer.

    On a Mac it runs with the system's own tools; elsewhere with stand-ins for
    the few that only macOS has. Applications, the home folder and the Dock
    are folders of the test either way.
    """

    SCRIPT = ROOT / "scripts" / "install-macos.sh"

    def setUp(self):
        import functools
        import http.server
        import threading

        self.d = Path(tempfile.mkdtemp()).resolve()
        self.addCleanup(shutil.rmtree, self.d, True)
        self.site, self.home, self.apps, self.state = (self.d / n for n in ("site", "home", "Applications", "state"))
        for p in (self.site / "feed", self.home, self.apps, self.state):
            p.mkdir(parents=True)
        self.mac = sys.platform == "darwin"
        self.arch = {"arm64": "aarch64", "x86_64": "x64"}[os.uname().machine] if self.mac else "aarch64"
        path = os.environ["PATH"]
        if not self.mac:
            bin_ = self.d / "bin"
            bin_.mkdir()
            for name, text in MAC_STUBS.items():
                (bin_ / name).write_text(text)
                (bin_ / name).chmod(0o755)
            path = f"{bin_}:{path}"

        class Quiet(http.server.SimpleHTTPRequestHandler):
            def log_message(self, *a):
                pass

        self.httpd = http.server.ThreadingHTTPServer(("127.0.0.1", 0), functools.partial(Quiet, directory=str(self.site)))
        threading.Thread(target=self.httpd.serve_forever, daemon=True).start()
        self.addCleanup(self.httpd.server_close)
        self.addCleanup(self.httpd.shutdown)
        self.base = f"http://127.0.0.1:{self.httpd.server_address[1]}"
        self.env = {
            "PATH": path, "HOME": str(self.home), "MAC_STATE": str(self.state), "TMPDIR": str(self.d),
            "LAKE_FEED_BASE": f"{self.base}/feed",
        }

    # -- a release, as release.yml and feed.yml leave it --

    def release(self, v: str, channels=("beta", "stable"), **app):
        folder = self.site / f"v{v}"
        folder.mkdir()
        build = self.d / f"build-{v}"
        fake_lake_app(build, v, **app)
        for arch in ("aarch64", "x64"):
            name = f"Lake_{v}_{arch}.app.tar.gz"
            subprocess.run(["tar", "-czf", str(folder / name), "-C", str(build), "Lake.app"], check=True)
            (folder / (name + ".sig")).write_text("signature\n")
        m = feed.build_manifest(v, folder, f"{self.base}/v{v}", f'Notes with "version": "9.9.9" in them', "2026-12-21T00:00:00Z")
        sums = subprocess.run("shasum -a 256 Lake_*.tar.gz", shell=True, cwd=folder, capture_output=True, text=True, check=True).stdout
        (folder / "SHA256SUMS.txt").write_text(sums)
        f = feed.Feed(self.site / "feed")
        f.publish(m)
        if "stable" in channels:
            f.promote(v)
        f.render()
        return folder

    def install(self, *args, **env):
        return subprocess.run(
            ["bash", str(self.SCRIPT), "--to", str(self.apps), "--no-open", *args],
            env={**self.env, **env}, capture_output=True, text=True,
        )

    def installed(self):
        exe = self.apps / "Lake.app" / "Contents" / "MacOS" / "Lake"
        return subprocess.run([str(exe)], capture_output=True, text=True).stdout.strip() if exe.exists() else None

    def leftovers(self):
        return sorted(p.name for p in self.apps.iterdir() if p.name != "Lake.app")

    # -- tests --

    def test_installs_the_stable_version_and_runs_again_without_downloading(self):
        self.release("0.1.0")
        self.release("0.2.0-beta.1", channels=("beta",))
        r = self.install()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.installed(), "0.1.0")
        self.assertEqual(self.leftovers(), [])
        self.assertIn("Lake 0.1.0", r.stdout)
        # nothing it was not asked for
        self.assertFalse((self.home / "Library").exists())
        shutil.rmtree(self.site / "v0.1.0")  # a second run needs no download
        r = self.install()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("already", r.stdout)
        self.assertEqual(self.installed(), "0.1.0")

    def test_beta_channel_and_intel(self):
        self.release("0.1.0")
        self.release("0.2.0-beta.1", channels=("beta",))
        r = self.install("--channel", "beta")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.installed(), "0.2.0-beta.1")
        if not self.mac:
            shutil.rmtree(self.apps / "Lake.app")
            r = self.install(FAKE_ARCH="x86_64")
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertIn("_x64.app.tar.gz", (self.site / "feed" / "stable.json").read_text())
            self.assertEqual(self.installed(), "0.1.0")

    def test_replaces_an_older_copy_and_never_a_newer_one(self):
        self.release("0.1.0")
        self.assertEqual(self.install().returncode, 0)
        self.release("0.2.0")
        r = self.install()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.installed(), "0.2.0")
        self.assertIn("0.1.0 was replaced by 0.2.0", r.stdout)
        self.assertEqual(self.leftovers(), [])
        # a copy from the beta channel stays when stable is behind it
        shutil.rmtree(self.apps / "Lake.app")
        fake_lake_app(self.apps, "0.10.0-beta.1")
        r = self.install()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.installed(), "0.10.0-beta.1")
        self.assertIn("Leaving it", r.stdout)

    def test_a_copy_with_the_old_program_name_is_replaced(self):
        self.release("0.1.0")
        fake_lake_app(self.apps, "0.1.0", executable="lake-desktop")
        r = self.install()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(self.installed(), "0.1.0")
        self.assertFalse((self.apps / "Lake.app" / "Contents" / "MacOS" / "lake-desktop").exists())

    def test_a_bad_download_installs_nothing_and_keeps_the_copy_you_had(self):
        self.release("0.1.0")
        self.assertEqual(self.install().returncode, 0)
        folder = self.release("0.2.0")
        name = f"Lake_0.2.0_{self.arch}.app.tar.gz"
        good = (folder / name).read_bytes()
        cases = {
            "checksum": lambda: (folder / name).write_bytes(good + b"x"),
            "does not list": lambda: (folder / "SHA256SUMS.txt").write_text("0" * 64 + "  other.tar.gz\n"),
            "checksums": lambda: (folder / "SHA256SUMS.txt").unlink(),
            "download failed": lambda: (folder / name).unlink(),
        }
        sums = (folder / "SHA256SUMS.txt").read_text()
        for expect, breakage in cases.items():
            (folder / name).write_bytes(good)
            (folder / "SHA256SUMS.txt").write_text(sums)
            breakage()
            r = self.install()
            self.assertNotEqual(r.returncode, 0, expect)
            self.assertIn(expect, r.stderr)
            self.assertEqual(self.installed(), "0.1.0", expect)
            self.assertEqual(self.leftovers(), [], expect)

    def test_refuses_an_archive_that_is_not_the_lake_it_announced(self):
        self.release("0.1.0")
        self.assertEqual(self.install().returncode, 0)
        for v, app, expect in [
            ("0.2.0", {"identifier": "com.example.other"}, "is not Lake"),
            ("0.3.0", {"executable": "lake-desktop"}, "no program inside"),
        ]:
            self.release(v, **app)
            r = self.install()
            self.assertNotEqual(r.returncode, 0, expect)
            self.assertIn(expect, r.stderr)
            self.assertEqual(self.installed(), "0.1.0")
            self.assertEqual(self.leftovers(), [])
        # the archive is another version than the feed says
        folder = self.release("0.4.0")
        other = self.d / "other"
        fake_lake_app(other, "0.3.9")
        name = f"Lake_0.4.0_{self.arch}.app.tar.gz"
        subprocess.run(["tar", "-czf", str(folder / name), "-C", str(other), "Lake.app"], check=True)
        sums = subprocess.run("shasum -a 256 Lake_*.tar.gz", shell=True, cwd=folder, capture_output=True, text=True, check=True).stdout
        (folder / "SHA256SUMS.txt").write_text(sums)
        r = self.install()
        self.assertIn("is Lake 0.3.9, not 0.4.0", r.stderr)
        self.assertEqual(self.installed(), "0.1.0")

    def test_an_empty_channel_and_a_feed_that_points_elsewhere(self):
        r = self.install()
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("no Lake release on the stable channel yet", r.stderr)
        self.assertEqual(self.leftovers(), [])
        self.release("0.1.0")
        stable = self.site / "feed" / "stable.json"
        doc = json.loads(stable.read_text())
        for key in doc["platforms"]:
            doc["platforms"][key]["url"] = "ftp://elsewhere.test/Lake_0.1.0_aarch64.app.tar.gz"
        stable.write_text(json.dumps(doc, indent=2) + "\n")
        r = self.install()
        self.assertIn("not an https address", r.stderr)
        r = self.install(LAKE_FEED_BASE="http://elsewhere.test/feed")
        self.assertIn("must be an https address", r.stderr)
        self.assertIsNone(self.installed())

    def test_refuses_while_lake_is_open(self):
        self.release("0.1.0")
        running = self.d / "Lake"
        shutil.copy(shutil.which("sleep"), running)
        p = subprocess.Popen([str(running), "60"])
        try:
            r = self.install()
        finally:
            p.kill(); p.wait()
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("Lake is open", r.stderr)
        self.assertIsNone(self.installed())

    def test_options_set_what_lakes_own_switches_set(self):
        self.release("0.1.0")
        r = self.install("--auto-update", "--open-at-login")
        self.assertEqual(r.returncode, 0, r.stderr)
        prefs = json.loads((self.home / "Library" / "Application Support" / "audio.droplet.lake" / "updates.json").read_text())
        self.assertEqual(prefs, {"auto": True, "channel": "stable"})
        agent = (self.home / "Library" / "LaunchAgents" / "audio.droplet.lake.plist").read_text()
        exe = self.apps / "Lake.app" / "Contents" / "MacOS" / "Lake"
        self.assertIn(f"<string>{exe}</string>", agent)
        # the names Lake's own code uses, so its switch reads and rewrites this same file
        rust = (ROOT / "apps/desktop/src-tauri/src/login_item.rs").read_text()
        self.assertIn('MACOS_LABEL: &str = "audio.droplet.lake"', rust)
        self.assertIn("<key>AbandonProcessGroup</key>", rust)
        for needle in ("<key>Label</key>\n  <string>audio.droplet.lake</string>", "<key>RunAtLoad</key>\n  <true/>",
                       "<key>AbandonProcessGroup</key>\n  <true/>", "<array><string>audio.droplet.lake</string></array>"):
            self.assertIn(needle, agent)
        self.assertIn('"mainBinaryName": "Lake"', (ROOT / "apps/desktop/src-tauri/tauri.macos.conf.json").read_text())
        self.assertIn('"identifier": "audio.droplet.lake"', (ROOT / "apps/desktop/src-tauri/tauri.conf.json").read_text())
        if self.mac:
            subprocess.run(["plutil", "-lint", str(self.home / "Library" / "LaunchAgents" / "audio.droplet.lake.plist")], check=True, capture_output=True)

    @unittest.skipIf(sys.platform == "darwin", "the Dock is the real one on a Mac; ci.yml does not touch it")
    def test_dock_is_added_once_and_lake_is_opened(self):
        self.release("0.1.0")
        r = subprocess.run(["bash", str(self.SCRIPT), "--to", str(self.apps), "--dock"], env=self.env, capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr)
        app = str(self.apps / "Lake.app")
        self.assertEqual((self.state / "opened").read_text().split(), [app])
        self.assertEqual((self.state / "dock").read_text().count(f"<string>{app}</string>"), 1)
        self.assertEqual((self.state / "killed").read_text().split(), ["Dock"])
        r = subprocess.run(["bash", str(self.SCRIPT), "--to", str(self.apps), "--dock", "--no-open"], env=self.env, capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("in the Dock already", r.stdout)
        self.assertEqual((self.state / "dock").read_text().count("Lake.app"), 1)
        self.assertEqual((self.state / "killed").read_text().split(), ["Dock"])

    def test_bad_arguments(self):
        for args, expect in [(["--channel", "nightly"], "stable or beta"), (["--frobnicate"], "unknown option"), (["--channel"], "needs")]:
            r = self.install(*args)
            self.assertNotEqual(r.returncode, 0)
            self.assertIn(expect, r.stderr)


class SetupTestflight(unittest.TestCase):
    """setup-testflight.sh against the stand-in GitHub, a stand-in for Apple's API that checks every token,
    and a stand-in for Apple's website: a certificate authority that signs the script's request."""

    # curl, as the script calls it: Apple's state is files in $APPLE_STATE
    CURL = r"""#!/usr/bin/env python3
import base64, json, os, shutil, subprocess, sys, time
from pathlib import Path
S = Path(os.environ["APPLE_STATE"]); a = sys.argv[1:]
def opt(flag): return a[a.index(flag) + 1] if flag in a else None
def answer(status, body):
    Path(opt("-o")).write_text(json.dumps(body)); sys.stdout.write(str(status)); sys.exit(0)
def refuse(status, detail): answer(status, {"errors": [{"status": str(status), "detail": detail}]})
def unb64(t): return base64.urlsafe_b64decode(t + "=" * (-len(t) % 4))
url = a[-1]; method = opt("-X")
if url.startswith("https://www.apple.com/certificateauthority/"):
    # Apple's intermediate certificates: one is there, the others are not
    if not url.endswith("/AppleWWDRCAG3.cer"): sys.exit(22)
    shutil.copy(S / "ca.cer", opt("-o")); sys.exit(0)
assert url.startswith("https://api.appstoreconnect.apple.com/v1/"), url
path, _, query = url[len("https://api.appstoreconnect.apple.com/v1/"):].partition("?")
with (S / "calls").open("a") as f: f.write(f"{method} {path}\n")
head, claims, sig = next(x for x in a if x.startswith("Authorization: Bearer "))[22:].split(".")
h, c, raw = json.loads(unb64(head)), json.loads(unb64(claims)), unb64(sig)
def der_int(b):
    b = b.lstrip(b"\0") or b"\0"
    b = (b"\0" + b) if b[0] & 0x80 else b
    return bytes([2, len(b)]) + b
body = der_int(raw[:32]) + der_int(raw[32:])
(S / "sig.der").write_bytes(bytes([0x30, len(body)]) + body)
(S / "signed").write_text(f"{head}.{claims}")
good = len(raw) == 64 and subprocess.run(["openssl", "dgst", "-sha256", "-verify", str(S / "public.pem"), "-signature", str(S / "sig.der"),
                                          str(S / "signed")], capture_output=True).returncode == 0
now = time.time()
if not (good and h == {"alg": "ES256", "kid": "ABCDE12345", "typ": "JWT"} and c["iss"] == (S / "issuer").read_text()
        and c["aud"] == "appstoreconnect-v1" and now - 60 < c["iat"] <= now + 1 and c["exp"] - c["iat"] <= 1200):
    refuse(401, "Authentication credentials are missing or invalid.")
if path == "apps" and method == "GET":
    if (S / "role").read_text() == "NONE": refuse(403, "This request is forbidden for security reasons")
    assert "filter%5BbundleId%5D=" in query, query
    asked = len([l for l in (S / "calls").read_text().splitlines() if l == "GET apps"])
    # the person makes the app on Apple's page between two questions
    there = (S / "app-after").exists() and asked > int((S / "app-after").read_text())
    answer(200, {"data": [{"type": "apps", "id": "6700000001", "attributes": {"bundleId": "audio.droplet.demo"}}] if there else
                         [{"type": "apps", "id": "1", "attributes": {"bundleId": "audio.droplet.demo.other"}}]})
# the key is a Developer's: the script only ever reads
sys.exit(f"apple stub: unexpected {method} {path}")
"""

    ISSUER = "69a6de7e-6b7b-47e3-e053-5b8c7c11a4d1"
    TEAM = "TEAM123456"

    def setUp(self):
        self.d = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.d)
        self.state, self.apple, self.home = self.d / "github", self.d / "apple", self.d / "home"
        bin_ = self.d / "bin"
        self.downloads = self.d / "My Downloads"  # a space, as Terminal escapes it when a file is dragged in
        for p in (self.state, self.apple, self.home, bin_, self.d / "tmp", self.downloads):
            p.mkdir()
        for name, text in (("gh", GH_STUB), ("curl", self.CURL)):
            (bin_ / name).write_text(text)
            (bin_ / name).chmod(0o755)
        self.p8 = self.downloads / "AuthKey_ABCDE12345.p8"
        self.ssl("genpkey", "-algorithm", "EC", "-pkeyopt", "ec_paramgen_curve:P-256", "-out", self.p8)
        self.ssl("pkey", "-in", self.p8, "-pubout", "-out", self.apple / "public.pem")
        self.ssl("req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2", "-subj", "/CN=Stand-in for Apple's intermediate",
                 "-keyout", self.apple / "ca.key", "-out", self.apple / "ca.pem")
        self.ssl("x509", "-in", self.apple / "ca.pem", "-outform", "DER", "-out", self.apple / "ca.cer")
        (self.apple / "issuer").write_text(self.ISSUER)
        (self.apple / "role").write_text("DEVELOPER")
        (self.apple / "app-after").write_text("1")  # made after the script first asks
        self.kept = self.home / "Lake-release-keys/testflight"
        self.env = {"PATH": f"{bin_}:{os.environ['PATH']}", "HOME": str(self.home), "TMPDIR": str(self.d / "tmp"),
                    "GH_STATE": str(self.state), "APPLE_STATE": str(self.apple), "LAKE_REPO": "someone/lake"}

    @staticmethod
    def ssl(*args, **more):
        return subprocess.run(["openssl", *map(str, args)], check=True, capture_output=True, **more).stdout

    def run_setup(self, *typed):
        """Runs the script; each thing typed is one line (a dragged file's path, a pasted id, or a bare Return)."""
        lines = "".join(str(t).replace(" ", "\\ ") + "\n" if isinstance(t, Path) else f"{t}\n" for t in typed)
        return subprocess.run(["bash", str(HERE / "setup-testflight.sh")], env=self.env, input=lines, capture_output=True, text=True)

    def certificate(self, kind="Apple Distribution", request=None) -> Path:
        """What developer.apple.com hands back for a request file: a certificate, as a .cer."""
        public = self.d / "tmp/requested.pem"
        public.write_bytes(self.ssl("req", "-in", request or self.kept / "Lake-TestFlight.certSigningRequest", "-noout", "-pubkey"))
        cer = self.downloads / f"{kind.split()[-1].lower()}.cer"
        self.ssl("x509", "-new", "-subj", f"/UID={self.TEAM}/CN={kind}: Someone Else ({self.TEAM})/OU={self.TEAM}/O=Someone Else/C=US",
                 "-force_pubkey", public, "-CA", self.apple / "ca.pem", "-CAkey", self.apple / "ca.key", "-days", "1",
                 "-outform", "DER", "-out", cer)
        return cer

    def profile(self, cer: Path, name="store", **changes) -> Path:
        """What developer.apple.com hands back as a profile: a property list, signed by Apple."""
        import datetime, plistlib
        says = {"UUID": "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0", "Name": "Droplet demo TestFlight", "TeamIdentifier": [self.TEAM],
                "ExpirationDate": datetime.datetime(2099, 1, 1), "DeveloperCertificates": [cer.read_bytes()],
                "Entitlements": {"application-identifier": f"{self.TEAM}.audio.droplet.demo", "get-task-allow": False,
                                 "com.apple.developer.team-identifier": self.TEAM}}
        says.update(changes)
        plain = self.d / "tmp/profile.plist"
        plain.write_bytes(plistlib.dumps(says))
        out = self.downloads / f"{name}.mobileprovision"
        self.ssl("smime", "-sign", "-binary", "-nodetach", "-in", plain, "-signer", self.apple / "ca.pem", "-inkey", self.apple / "ca.key",
                 "-outform", "DER", "-out", out)
        return out

    def from_apples_site(self) -> tuple[Path, Path]:
        """The first run makes the request and stops for the certificate; this is the person at Apple's pages."""
        r = self.run_setup()
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("https://developer.apple.com/account/resources/certificates/add", r.stdout)
        cer = self.certificate()
        return cer, self.profile(cer)

    def secrets(self) -> dict:
        return {f.name.split(".", 1)[1]: f.read_text() for f in self.state.glob("secrets-env.*")}

    def asked(self) -> list[str]:
        f = self.apple / "calls"
        return f.read_text().splitlines() if f.exists() else []

    def github_untouched(self):
        calls = (self.state / "calls").read_text()
        self.assertNotIn("secret set", calls)
        self.assertNotIn("-X P", calls)
        self.assertEqual(self.secrets(), {})

    def test_a_run_makes_the_request_and_the_next_stores_what_signing_needs_for_main_only(self):
        r = self.run_setup()
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("\"Apple Distribution\"", r.stdout)
        self.assertIn("no answer. Run this again", r.stderr)
        key, request = self.kept / "distribution.key", self.kept / "Lake-TestFlight.certSigningRequest"
        self.assertEqual(key.stat().st_mode & 0o777, 0o600)
        self.assertEqual(self.kept.stat().st_mode & 0o777, 0o700)
        made = key.read_text()
        self.github_untouched()
        self.assertEqual(self.asked(), [])

        cer = self.certificate()
        profile = self.profile(cer)
        r = self.run_setup(cer, "", profile, self.p8, f" {self.ISSUER.upper()} ", "")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertEqual(key.read_text(), made, "the request Apple signed was made from this key")
        for page in ("identifiers/add/bundleId", "profiles/add"):
            self.assertIn(f"https://developer.apple.com/account/resources/{page}\n", r.stdout)
        self.assertIn("type  audio.droplet.demo", r.stdout)
        # the lowest role that may upload, never Admin
        self.assertIn("choose \"Developer\"", r.stdout)
        # Apple is only asked whether the app exists: before and after the person makes it
        self.assertEqual(self.asked(), ["GET apps", "GET apps"])
        self.assertNotIn("Admin", r.stdout)
        got = self.secrets()
        self.assertEqual(sorted(got), ["TESTFLIGHT_API_ISSUER", "TESTFLIGHT_API_KEY_ID", "TESTFLIGHT_API_KEY_P8", "TESTFLIGHT_CERTIFICATE",
                                       "TESTFLIGHT_CERTIFICATE_PASSWORD", "TESTFLIGHT_PROFILE", "TESTFLIGHT_TEAM_ID"])
        self.assertEqual((got["TESTFLIGHT_API_KEY_ID"], got["TESTFLIGHT_API_ISSUER"], got["TESTFLIGHT_TEAM_ID"]), ("ABCDE12345", self.ISSUER, self.TEAM))
        self.assertEqual(got["TESTFLIGHT_API_KEY_P8"], self.p8.read_text())
        self.assertEqual(base64.b64decode(got["TESTFLIGHT_PROFILE"]), profile.read_bytes())
        # the certificate travels with its key and Apple's intermediate, locked with the stored password
        packed = self.d / "tmp/packed.p12"
        packed.write_bytes(base64.b64decode(got["TESTFLIGHT_CERTIFICATE"]))
        inside = self.ssl("pkcs12", "-in", packed, "-nodes", "-passin", "pass:" + got["TESTFLIGHT_CERTIFICATE_PASSWORD"]).decode()
        self.assertEqual(inside.count("BEGIN CERTIFICATE"), 2)
        self.assertIn("Apple Distribution: Someone Else", inside)
        self.assertIn("Stand-in for Apple's intermediate", inside)
        packed_key = self.d / "tmp/packed.key"
        packed_key.write_text(inside)
        self.assertEqual(self.ssl("rsa", "-in", packed_key, "-noout", "-modulus"), self.ssl("rsa", "-in", key, "-noout", "-modulus"))
        self.assertGreaterEqual(len(got["TESTFLIGHT_CERTIFICATE_PASSWORD"]), 24)
        self.assertEqual((self.state / "policies").read_text(), "branch:main\n")
        calls = (self.state / "calls").read_text()
        self.assertIn("-X PUT repos/someone/lake/environments/testflight", calls)
        self.assertNotIn("reviewers", calls)
        # the app did not exist: the page to make it on, then the app's own TestFlight page
        self.assertIn("https://appstoreconnect.apple.com/apps\n", r.stdout)
        self.assertIn("Droplet demo - audio.droplet.demo", r.stdout)
        self.assertIn("https://appstoreconnect.apple.com/apps/6700000001/testflight/ios", r.stdout)
        # Apple offers the key once: a copy only its owner can read
        self.assertEqual((self.kept / self.p8.name).read_text(), self.p8.read_text())
        self.assertEqual((self.kept / self.p8.name).stat().st_mode & 0o777, 0o600)

        # again, with nothing typed: everything is on this Mac, nothing is asked for and GitHub is repaired
        (self.apple / "calls").unlink()
        (self.apple / "app-after").write_text("0")
        for f in self.state.glob("secrets-env*"):
            f.unlink()
        r = self.run_setup()
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertEqual(self.asked(), ["GET apps"])
        self.assertNotIn("developer.apple.com", r.stdout)
        self.assertIn("is there already", r.stdout)
        self.assertEqual((self.state / "policies").read_text(), "branch:main\n")
        self.assertEqual(sorted(self.secrets()), sorted(got))
        self.assertEqual(self.secrets()["TESTFLIGHT_PROFILE"], got["TESTFLIGHT_PROFILE"])

    def test_lakes_notarization_key_uploads_when_it_is_on_this_mac(self):
        lake = self.home / "Lake-release-keys/apple"
        lake.mkdir(parents=True)
        shutil.copy(self.p8, lake / self.p8.name)
        (lake / "issuer-id").write_text(self.ISSUER)
        cer, profile = self.from_apples_site()
        r = self.run_setup(cer, "", profile, "")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn("Lake's notarization key (AuthKey_ABCDE12345.p8", r.stdout)
        for unasked in ("Issuer ID", "choose \"Developer\"", "appstoreconnect.apple.com/access"):
            self.assertNotIn(unasked, r.stdout)
        self.assertEqual(self.secrets()["TESTFLIGHT_API_KEY_P8"], self.p8.read_text())
        self.assertEqual(self.secrets()["TESTFLIGHT_API_ISSUER"], self.ISSUER)
        self.assertEqual(list(self.kept.glob("AuthKey_*")), [], "no second copy of a key that is already kept")

    def test_what_comes_back_from_apples_site_is_checked_before_it_is_kept(self):
        import datetime
        self.from_apples_site()
        # the wrong kind of certificate, one made from another request, and a file that is none
        other = self.d / "tmp/other.csr"
        self.ssl("req", "-new", "-newkey", "rsa:2048", "-nodes", "-subj", "/CN=someone", "-keyout", self.d / "tmp/other.key", "-out", other)
        for dragged, why in ((self.certificate("Apple Development"), "TestFlight needs \"Apple Distribution\""),
                             (self.certificate("Apple Distribution", other), "was not made from this Mac's request file"),
                             (self.p8, "not a certificate"), (self.downloads / "nothing.cer", "there is no file")):
            r = self.run_setup(dragged)
            self.assertNotEqual(r.returncode, 0)
            self.assertIn(why, r.stderr)
            self.assertFalse((self.kept / "distribution.pem").exists())
        cer = self.certificate()
        profile = self.profile(cer)
        r = self.run_setup(cer)
        self.assertIn("certificate: Apple Distribution: Someone Else", r.stdout)
        # a profile for another app, for named devices, for another certificate, one that ran out, and a file that is none
        stranger = self.downloads / "stranger.cer"
        self.ssl("x509", "-in", self.apple / "ca.pem", "-outform", "DER", "-out", stranger)
        for name, changes, why in (
                ("other-app", {"Entitlements": {"application-identifier": f"{self.TEAM}.audio.droplet.lake"}}, f"not {self.TEAM}.audio.droplet.demo"),
                ("devices", {"ProvisionedDevices": ["00008030-000000000000002E"]}, "not an \"App Store Connect\" one"),
                ("debug", {"Entitlements": {"application-identifier": f"{self.TEAM}.audio.droplet.demo", "get-task-allow": True}}, "not an \"App Store Connect\" one"),
                ("other-certificate", {"DeveloperCertificates": [stranger.read_bytes()]}, "made for another certificate"),
                ("old", {"ExpirationDate": datetime.datetime(2020, 1, 1)}, "has run out")):
            r = self.run_setup("", self.profile(cer, name, **changes))
            self.assertNotEqual(r.returncode, 0, name)
            self.assertIn(why, r.stderr)
            self.assertFalse((self.kept / "testflight.mobileprovision").exists())
        r = self.run_setup("", cer)
        self.assertIn("not a provisioning profile", r.stderr)
        self.github_untouched()
        self.assertEqual(self.asked(), [])
        # and the right one carries on from there
        r = self.run_setup("", profile, self.p8, self.ISSUER, "")
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertEqual(self.secrets()["TESTFLIGHT_TEAM_ID"], self.TEAM)

        # a certificate made anew later: the profile kept for the old one is set aside, not uploaded
        for f in self.state.glob("secrets-env*"):
            f.unlink()
        (self.kept / "distribution.pem").unlink()
        (self.kept / "distribution.key").unlink()
        (self.kept / "Lake-TestFlight.certSigningRequest").unlink()
        self.run_setup()
        r = self.run_setup(self.certificate())
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("made for another certificate", r.stderr)
        self.assertTrue((self.kept / "testflight.mobileprovision.old").exists())
        self.assertEqual(self.secrets(), {})

    def test_a_key_apple_refuses_changes_nothing_on_github(self):
        cer, profile = self.from_apples_site()
        r = self.run_setup(cer, "", profile, self.p8, "11111111-2222-3333-4444-555555555555")
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("Apple refused the key", r.stderr)
        (self.kept / "issuer-id").unlink()
        r = self.run_setup("not-an-issuer")
        self.assertIn("not an Issuer ID", r.stderr)
        # a key that may not even see the apps
        (self.apple / "role").write_text("NONE")
        r = self.run_setup(self.ISSUER)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("needs the role Developer", r.stderr)
        # a file that is no key of this account, and files that are no key at all
        (self.apple / "role").write_text("DEVELOPER")
        (self.kept / self.p8.name).unlink()
        other = self.d / "tmp/AuthKey_ABCDE12345.p8"
        self.ssl("genpkey", "-algorithm", "EC", "-pkeyopt", "ec_paramgen_curve:P-256", "-out", other)
        r = self.run_setup(other)
        self.assertIn("Apple refused the key", r.stderr)
        (self.kept / self.p8.name).unlink()
        for bad, why in ((self.downloads / "AuthKey_NOWHERE123.p8", "no file"), (cer, "not Apple's file name")):
            r = self.run_setup(bad)
            self.assertNotEqual(r.returncode, 0)
            self.assertIn(why, r.stderr)
        self.github_untouched()

    def test_refuses_an_environment_other_branches_can_use_and_a_stranger(self):
        cer, profile = self.from_apples_site()
        (self.state / "policies").write_text("branch:main\nbranch:feat/*\n")
        r = self.run_setup(cer, "", profile, self.p8, self.ISSUER, "")
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("lets more than main use it", r.stderr)
        self.assertEqual(self.secrets(), {})
        (self.state / "policies").unlink()
        (self.state / "not-admin").touch()
        before = self.asked()
        r = self.run_setup()
        self.assertIn("not signed in as an admin", r.stderr)
        self.assertEqual(self.asked(), before, "Apple is not asked by someone who cannot finish")
        self.assertEqual(self.secrets(), {})


class SetupCutRelease(unittest.TestCase):
    """setup-cut-release.sh against the stand-in GitHub, with the real ssh-keygen."""

    REVIEW, TAGS = "main: reviewed pull requests with green CI", "release tags: admins only"

    def setUp(self):
        self.d = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.d)
        self.state = self.d / "github"
        bin_ = self.d / "bin"
        for p in (self.state, bin_, self.d / "home", self.d / "tmp"):
            p.mkdir()
        (bin_ / "gh").write_text(GH_STUB)
        (bin_ / "gh").chmod(0o755)
        self.env = {"PATH": f"{bin_}:{os.environ['PATH']}", "HOME": str(self.d / "home"), "TMPDIR": str(self.d / "tmp"),
                    "GH_STATE": str(self.state), "LAKE_REPO": "someone/lake"}
        admin = {"actor_id": 5, "actor_type": "RepositoryRole", "bypass_mode": "always"}
        self.put_rulesets([
            {"id": 1, "name": "main: no force pushes, no deletion", "target": "branch", "enforcement": "active", "source": "someone/lake",
             "conditions": {}, "rules": [{"type": "non_fast_forward"}], "bypass_actors": []},
            {"id": 2, "name": self.REVIEW, "target": "branch", "enforcement": "active", "source": "someone/lake", "_links": {},
             "conditions": {"ref_name": {"include": ["~DEFAULT_BRANCH"], "exclude": []}},
             "rules": [{"type": "pull_request", "parameters": {"required_approving_review_count": 1}}], "bypass_actors": [admin]},
            {"id": 3, "name": self.TAGS, "target": "tag", "enforcement": "active", "source": "someone/lake",
             "conditions": {"ref_name": {"include": ["refs/tags/v*"], "exclude": []}}, "rules": [{"type": "creation"}], "bypass_actors": [admin]},
        ])

    def put_rulesets(self, sets):
        (self.state / "rulesets.json").write_text(json.dumps(sets))

    def rulesets(self) -> dict:
        return {r["name"]: r for r in json.loads((self.state / "rulesets.json").read_text())}

    def keys(self) -> list:
        f = self.state / "keys.json"
        return json.loads(f.read_text()) if f.exists() else []

    def run_setup(self, *args):
        return subprocess.run(["bash", str(HERE / "setup-cut-release.sh"), *args], env=self.env, capture_output=True, text=True)

    def writes(self) -> list[str]:
        f = self.state / "calls"
        return [c for c in (f.read_text().splitlines() if f.exists() else [])
                if c.split()[:2] == ["secret", "set"] or any(f"-X {m}" in c for m in ("POST", "PUT", "DELETE"))]

    def test_first_run_sets_everything_and_keeps_no_key(self):
        r = self.run_setup()
        self.assertEqual(r.returncode, 0, r.stderr)
        (key,) = self.keys()
        self.assertEqual((key["title"], key["read_only"]), ("Cut release workflow", False))
        self.assertTrue(key["key"].startswith("ssh-ed25519 "))
        private = (self.state / "secrets-env.CUT_RELEASE_DEPLOY_KEY").read_text()
        self.assertIn("BEGIN OPENSSH PRIVATE KEY", private)
        # the secret is the private half of the key GitHub was given
        (self.d / "k").write_text(private)
        (self.d / "k").chmod(0o600)
        pub = subprocess.run(["ssh-keygen", "-y", "-f", str(self.d / "k")], capture_output=True, text=True, check=True).stdout.split()
        self.assertEqual(pub[:2], key["key"].split()[:2])
        self.assertEqual(self.state.joinpath("policies").read_text().splitlines(), ["branch:main"])
        self.assertNotIn("reviewers", " ".join(self.writes()), "the trigger is the approval; signing keeps its own")
        sets = self.rulesets()
        deploy = {"actor_id": None, "actor_type": "DeployKey", "bypass_mode": "always"}
        for name in (self.REVIEW, self.TAGS):
            self.assertIn(deploy, sets[name]["bypass_actors"])
            self.assertEqual(len(sets[name]["bypass_actors"]), 2, "the admins stay on the list")
        self.assertEqual(sets[self.REVIEW]["rules"][0]["parameters"], {"required_approving_review_count": 1})
        self.assertEqual(sets["main: no force pushes, no deletion"]["bypass_actors"], [], "nobody force-pushes main")
        # nothing of the key is left on this computer, and it was never printed
        self.assertEqual(list((self.d / "tmp").iterdir()), [])
        self.assertNotIn("OPENSSH", r.stdout + r.stderr)

    def test_running_it_again_changes_nothing(self):
        self.assertEqual(self.run_setup().returncode, 0)
        before = (self.keys(), self.rulesets(), (self.state / "secrets-env.CUT_RELEASE_DEPLOY_KEY").read_text())
        (self.state / "calls").unlink()
        r = self.run_setup()
        self.assertEqual(r.returncode, 0, r.stderr)
        # the environment PUT sets a state; nothing else is written
        self.assertEqual([c for c in self.writes() if "/environments/cut-release " not in c + " "], [])
        self.assertEqual(before, (self.keys(), self.rulesets(), (self.state / "secrets-env.CUT_RELEASE_DEPLOY_KEY").read_text()))

    def test_a_half_finished_run_and_new_key_replace_the_pair(self):
        self.assertEqual(self.run_setup().returncode, 0)
        first = self.keys()[0]["key"]
        # the secret went missing: the key is useless, so both are made again
        (self.state / "secrets-env").write_text("")
        self.assertEqual(self.run_setup().returncode, 0)
        (second,) = self.keys()
        self.assertNotEqual(second["key"], first)
        r = self.run_setup("--new-key")
        self.assertEqual(r.returncode, 0, r.stderr)
        (third,) = self.keys()
        self.assertNotEqual(third["key"], second["key"])

    def test_refusals_change_nothing(self):
        (self.state / "not-admin").touch()
        r = self.run_setup()
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("admin", r.stderr)
        self.assertEqual(self.writes(), [])
        (self.state / "not-admin").unlink()
        # an environment that other branches may use would hand them the key
        (self.state / "env").touch()
        (self.state / "policies").write_text("branch:main\nbranch:*\n")
        r = self.run_setup()
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("branch:*", r.stderr)
        self.assertEqual(self.keys(), [])

    def test_deploy_keys_turned_off_in_the_organization(self):
        (self.state / "no-deploy-keys").touch()
        r = self.run_setup()
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("deploy keys turned off", r.stderr)
        self.assertFalse((self.state / "secrets-env.CUT_RELEASE_DEPLOY_KEY").exists())
        self.assertNotIn("DeployKey", (self.state / "rulesets.json").read_text())

    def test_without_rulesets_there_is_nothing_to_let_through(self):
        self.put_rulesets([])
        r = self.run_setup()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("nothing to change there", r.stdout)


class CutRelease(unittest.TestCase):
    """The scripts of cut-release.yml's plan and cut jobs, run against a repository made here."""

    def setUp(self):
        self.d = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.d)
        self.origin = self.d / "origin.git"
        self.git("init", "-q", "--bare", "-b", "main", str(self.origin), cwd=self.d)
        seed = self.clone("seed")
        (seed / "scripts/release").mkdir(parents=True)
        for f in ("version.py", "feed.py"):
            shutil.copy(HERE / f, seed / "scripts/release" / f)
        (seed / "Cargo.toml").write_text('[workspace]\nmembers = []\n\n[workspace.package]\nversion = "0.1.2"\n')
        (seed / "Cargo.lock").write_text('[[package]]\nname = "lake-core"\nversion = "0.1.2"\n')
        (seed / "CHANGELOG.md").write_text("# Changelog\n\n## Unreleased\n\n- A new thing.\n\n## 0.1.2 (2026-12-21)\n\n- Before.\n")
        (seed / "README.md").write_text("Lake\n")
        self.commit(seed, "start")
        self.git("push", "-q", "origin", "main", cwd=seed)
        bin_ = self.d / "bin"
        bin_.mkdir()
        # `cargo metadata` rewrites the workspace crates' versions in Cargo.lock
        (bin_ / "cargo").write_text("#!/bin/sh\nv=$(sed -n 's/^version = \"\\(.*\\)\"/\\1/p' Cargo.toml)\n"
                                    "sed -i.bak \"s/^version = .*/version = \\\"$v\\\"/\" Cargo.lock && rm Cargo.lock.bak\n")
        (bin_ / "cargo").chmod(0o755)
        self.tmp = self.d / "runner-temp"
        self.tmp.mkdir()
        text = (ROOT / ".github/workflows/cut-release.yml").read_text()
        self.files = re.search(r'(?m)^  RELEASE_FILES: "(.*)"$', text).group(1)
        self.plan_script = self.script(text, "The release commit")
        self.cut_script = self.script(text, "Push the release commit and its tag")

    @staticmethod
    def script(text: str, step: str) -> str:
        body = text[text.index(f"- name: {step}\n"):]
        body = body[body.index("        run: |\n") + len("        run: |\n"):]
        lines = []
        for line in body.splitlines():
            if line.strip() and not line.startswith("          "):
                break
            lines.append(line[10:])
        return "\n".join(lines)

    def git(self, *args, cwd):
        r = subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false", *args],
                           cwd=cwd, capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr)
        return r.stdout.strip()

    def clone(self, name: str) -> Path:
        self.git("clone", "-q", str(self.origin), name, cwd=self.d)
        return self.d / name

    def commit(self, repo: Path, message: str):
        self.git("add", "-A", cwd=repo)
        self.git("commit", "-q", "-m", message, cwd=repo)

    def run_step(self, script: str, repo: Path, **env):
        out = self.tmp / f"out-{len(list(self.tmp.iterdir()))}"
        r = subprocess.run(["bash", "-eo", "pipefail", "-c", script], cwd=repo, capture_output=True, text=True, env={
            "PATH": f"{self.d / 'bin'}:{os.environ['PATH']}", "HOME": str(self.d), "RUNNER_TEMP": str(self.tmp),
            "GITHUB_OUTPUT": str(out), "GITHUB_STEP_SUMMARY": str(self.tmp / "summary"), "RELEASE_FILES": self.files,
            "GIT_CONFIG_COUNT": "2", "GIT_CONFIG_KEY_0": "commit.gpgsign", "GIT_CONFIG_VALUE_0": "false",
            "GIT_CONFIG_KEY_1": "tag.gpgsign", "GIT_CONFIG_VALUE_1": "false", **env})
        outputs = dict(l.split("=", 1) for l in out.read_text().splitlines()) if out.exists() else {}
        return r, outputs

    def plan(self, bump="patch", exact="", channel="stable"):
        return self.run_step(self.plan_script, self.clone(f"plan-{len(list(self.d.iterdir()))}"), BUMP=bump, EXACT=exact, CHANNEL=channel)

    def cut(self, outputs: dict):
        return self.run_step(self.cut_script, self.clone(f"cut-{len(list(self.d.iterdir()))}"), VERSION=outputs["version"], BASE=outputs["base"])[0]

    def remote(self, *args) -> str:
        return self.git(*args, cwd=self.origin)

    def test_a_patch_release_lands_on_main_with_its_tag(self):
        start = self.remote("rev-parse", "main")
        r, out = self.plan()
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertEqual(out, {"version": "0.1.3", "base": start})
        self.assertIn("- A new thing.", (self.tmp / "summary").read_text())
        self.assertEqual(self.remote("rev-parse", "main"), start, "the plan job pushes nothing")
        r = self.cut(out)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertEqual(self.remote("rev-parse", "main^"), start)
        self.assertEqual(self.remote("log", "-1", "--format=%s", "main"), "chore: release 0.1.3")
        self.assertEqual(self.remote("rev-parse", "v0.1.3^{commit}"), self.remote("rev-parse", "main"))
        self.assertEqual(self.remote("cat-file", "-t", "v0.1.3"), "tag")
        self.assertEqual(sorted(self.remote("diff", "--name-only", start, "main").split()), sorted(self.files.split()))
        self.assertIn('version = "0.1.3"', self.remote("show", "main:Cargo.toml"))
        self.assertIn('version = "0.1.3"', self.remote("show", "main:Cargo.lock"))
        self.assertIn("## Unreleased\n\n## 0.1.3 (", self.remote("show", "main:CHANGELOG.md"))
        # the same version cannot be cut twice
        r, _ = self.plan(exact="0.1.3")
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("exists already", r.stdout)

    def test_minor_major_and_an_exact_beta(self):
        self.assertEqual(self.plan("minor")[1]["version"], "0.2.0")
        self.assertEqual(self.plan("major")[1]["version"], "1.0.0")
        self.assertEqual(self.plan(exact="v0.3.0-beta.1", channel="beta")[1]["version"], "0.3.0-beta.1")

    def test_refusals_push_nothing(self):
        start = self.remote("rev-parse", "main")
        for kw, expect in (
            (dict(exact="0.3.0-beta.1"), "Stable gets releases only"),
            (dict(exact="0.1.2"), "not newer"),
            (dict(exact="1.0; rm -rf ."), "is not a version"),
            (dict(exact="$(touch pwned)"), "is not a version"),
        ):
            r, out = self.plan(**kw)
            self.assertNotEqual(r.returncode, 0, kw)
            self.assertIn(expect, r.stdout + r.stderr)
            self.assertEqual(out, {})
        self.assertEqual(list(self.d.glob("*/pwned")), [])
        # nothing noted under Unreleased: there is nothing to tell people
        w = self.clone("w")
        (w / "CHANGELOG.md").write_text("# Changelog\n\n## Unreleased\n\n## 0.1.2 (2026-12-21)\n\n- Before.\n")
        self.commit(w, "no notes")
        self.git("push", "-q", "origin", "main", cwd=w)
        start = self.remote("rev-parse", "main")
        r, out = self.plan()
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("'## Unreleased' in CHANGELOG.md is empty", r.stderr)
        self.assertEqual(self.remote("rev-parse", "main"), start)
        self.assertEqual(self.remote("tag"), "")

    def test_main_moving_under_a_release_stops_it(self):
        _, out = self.plan()
        w = self.clone("w")
        (w / "README.md").write_text("Lake, changed\n")
        self.commit(w, "a merge in between")
        self.git("push", "-q", "origin", "main", cwd=w)
        moved = self.remote("rev-parse", "main")
        r = self.cut(out)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("main moved", r.stdout)
        self.assertEqual(self.remote("rev-parse", "main"), moved)
        self.assertEqual(self.remote("tag"), "")

    def test_the_cut_job_pushes_a_release_commit_and_nothing_else(self):
        # a plan job that was tampered with hands over a commit that also changes code
        _, out = self.plan()
        w = self.clone("w")
        self.git("am", "-q", str(self.tmp / "release.patch"), cwd=w)
        (w / "README.md").write_text("something else\n")
        self.git("add", "-A", cwd=w)
        self.git("commit", "-q", "--amend", "--no-edit", cwd=w)
        (self.tmp / "release.patch").write_text(self.git("format-patch", "-1", "--stdout", cwd=w) + "\n")
        start = self.remote("rev-parse", "main")
        r = self.cut(out)
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("is not one commit on main that changes", r.stdout)
        self.assertEqual(self.remote("rev-parse", "main"), start)
        self.assertEqual(self.remote("tag"), "")


class WaitForBuilds(unittest.TestCase):
    """wait-for-builds.sh against a stand-in gh that answers with a list of jobs, through the real jq."""

    GH = r"""#!/usr/bin/env python3
import json, os, subprocess, sys
from pathlib import Path
S = Path(os.environ["GH_STATE"]); a = sys.argv[1:]
n = int((S / "asked").read_text()) if (S / "asked").exists() else 0
(S / "asked").write_text(str(n + 1))
(S / "path").write_text(a[1])
answers = json.loads((S / "answers.json").read_text())
answer = answers[min(n, len(answers) - 1)]
if answer is None: sys.exit(1)
sys.stdout.write(subprocess.run(["jq", "-r", a[a.index("--jq") + 1]], input=json.dumps({"jobs": answer}), capture_output=True, text=True, check=True).stdout)
"""

    def setUp(self):
        self.d = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.d)
        (self.d / "bin").mkdir()
        (self.d / "bin/gh").write_text(self.GH)
        (self.d / "bin/gh").chmod(0o755)

    @staticmethod
    def job(name, status="completed", conclusion="success"):
        if conclusion == "starved":  # what GitHub leaves of a job no machine turned up for
            return {"name": name, "status": "completed", "conclusion": "cancelled", "runner_id": 0, "steps": []}
        return {"name": name, "status": status, "conclusion": conclusion if status == "completed" else None,
                "runner_id": 7, "steps": [{"name": "Set up job"}]}

    def builds(self, *states, prefix=""):
        names = ("Windows x64", "Linux x64", "macOS Apple silicon", "macOS Intel")
        jobs = [self.job(prefix + "Check the tag and open a draft"), self.job(prefix + "Sign, manifest and checksums", "in_progress")]
        return jobs + [self.job(f"{prefix}Build ({n})", *s) for n, s in zip(names, states)]

    def wait(self, *answers, minutes="1", tries=None):
        (self.d / "answers.json").write_text(json.dumps(list(answers)))
        r = subprocess.run(["bash", str(HERE / "wait-for-builds.sh"), "4"], capture_output=True, text=True, env={
            "PATH": f"{self.d / 'bin'}:{os.environ['PATH']}", "GH_STATE": str(self.d), "GH_REPO": "someone/lake", "RUN_ID": "7",
            "POLL_SECONDS": "0", "WAIT_MINUTES": minutes, **({"TRIES": tries} if tries else {})})
        return r, int((self.d / "asked").read_text())

    def test_waits_until_every_build_has_succeeded(self):
        ok, run = ("completed", "success"), ("in_progress",)
        r, asked = self.wait(
            self.builds(),                          # the matrix has not started yet
            None,                                   # GitHub did not answer
            self.builds(ok, run, ("queued",), run),
            self.builds(ok, ok, ok, run),
            self.builds(ok, ok, ok, ok))
        self.assertEqual((r.returncode, asked), (0, 5), r.stdout + r.stderr)
        self.assertIn("All 4 builds succeeded.", r.stdout)
        self.assertEqual((self.d / "path").read_text(), "repos/someone/lake/actions/runs/7/jobs?per_page=100&filter=latest")

    def test_called_from_cut_release_the_jobs_carry_its_name(self):
        ok = ("completed", "success")
        r, _ = self.wait(self.builds(ok, ok, ok, ok, prefix="Build and sign / ")
                         + [self.job("Publish", "queued"), self.job("Rebuild (not a release build)", "completed", "failure")])
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)

    def test_a_build_that_got_no_machine_is_waited_for_while_it_is_built_again(self):
        ok, run, starved = ("completed", "success"), ("in_progress",), ("completed", "starved")
        lister = "Build and sign / Which builds got no machine"
        again = "Build and sign / Build again (macOS Apple silicon)"
        first = self.builds(ok, ok, starved, ok, prefix="Build and sign / ")
        unused = self.job("Build and sign / Build again (${{ matrix.name }})", "completed", "skipped")
        r, asked = self.wait(
            self.builds(ok, run, starved, run, prefix="Build and sign / "),  # the other builds are still running
            first,                                                           # nothing has looked at it yet
            first + [self.job(lister, "in_progress")],
            first + [self.job(lister), unused, self.job(again, "queued")],
            first + [self.job(lister), unused, self.job(again, "in_progress")],
            first + [self.job(lister), unused, self.job(again)])
        self.assertEqual((r.returncode, asked), (0, 6), r.stdout + r.stderr)
        self.assertIn("no machine yet for macOS Apple silicon, which is tried again", r.stdout)
        self.assertIn("All 4 builds succeeded.", r.stdout)

    def test_a_second_try_that_fails_or_cannot_start_stops_the_signing(self):
        ok, starved = ("completed", "success"), ("completed", "starved")
        first = self.builds(ok, ok, starved, ok)
        for more, why in (
                ([self.job("Which builds got no machine"), self.job("Build again (macOS Apple silicon)", "completed", "failure")],
                 "Build again (macOS Apple silicon): failure"),
                ([self.job("Which builds got no machine"), self.job("Build again (macOS Apple silicon)", "completed", "starved")],
                 "Build (macOS Apple silicon): got no machine 2 times"),
                ([self.job("Which builds got no machine", "completed", "failure")],
                 "Build (macOS Apple silicon): got no machine and was not started again"),
                ([self.job("Which builds got no machine", "completed", "skipped")],
                 "Build (macOS Apple silicon): got no machine and was not started again")):
            (self.d / "asked").unlink(missing_ok=True)
            r, asked = self.wait(first + more, self.builds(ok, ok, ok, ok))
            self.assertEqual((r.returncode, asked), (1, 1), why + r.stdout)
            self.assertIn(why, r.stdout)

    def test_four_tries_are_waited_for_and_the_fourth_is_the_last(self):
        ok, starved = ("completed", "success"), ("completed", "starved")
        p = "Build and sign / "
        mac, looker = "macOS Apple silicon", p + "Which builds got no machine"
        unused = self.job(p + "Build, try 3 (${{ matrix.name }})", "completed", "skipped")
        first = self.builds(ok, ok, starved, starved, prefix=p) + [self.job(looker)]
        # Intel is built on its second try; Apple silicon gets no machine three times
        second = first + [self.job(p + "Build again (macOS Intel)"), self.job(p + f"Build again ({mac})", "completed", "starved")]
        third = second + [self.job(looker + ", after try 2"), unused, self.job(p + f"Build, try 3 ({mac})", "completed", "starved")]
        fourth = third + [self.job(looker + ", after try 3")]
        r, asked = self.wait(
            second,                                                  # nobody has looked at the second try yet
            second + [self.job(looker + ", after try 2", "in_progress")],
            third,
            fourth + [self.job(p + f"Build, try 4 ({mac})", "queued")],
            fourth + [self.job(p + f"Build, try 4 ({mac})", "in_progress")],
            fourth + [self.job(p + f"Build, try 4 ({mac})")], tries="4")
        self.assertEqual((r.returncode, asked), (0, 6), r.stdout + r.stderr)
        self.assertIn("All 4 builds succeeded.", r.stdout)
        # no machine the fourth time either: that was the last try
        (self.d / "asked").unlink()
        r, asked = self.wait(fourth + [self.job(p + f"Build, try 4 ({mac})", "completed", "starved")], first, tries="4")
        self.assertEqual((r.returncode, asked), (1, 1), r.stdout)
        self.assertIn(f"Build ({mac}): got no machine 4 times", r.stdout)
        # a later try that ran and broke, and a try nobody can start, stop it too
        for jobs, why in (
                (third[:-1] + [self.job(p + f"Build, try 3 ({mac})", "completed", "failure")], f"Build, try 3 ({mac}): failure"),
                (second + [self.job(looker + ", after try 2", "completed", "failure")], f"Build ({mac}): got no machine and was not started again")):
            (self.d / "asked").unlink()
            r, asked = self.wait(jobs, first, tries="4")
            self.assertEqual((r.returncode, asked), (1, 1), why + r.stdout)
            self.assertIn(why, r.stdout)

    def test_a_build_that_failed_or_was_cancelled_stops_the_signing_at_once(self):
        ok, run = ("completed", "success"), ("in_progress",)
        for how in ("failure", "cancelled", "skipped", "timed_out"):
            (self.d / "asked").unlink(missing_ok=True)
            r, asked = self.wait(self.builds(ok, run, ("completed", how), run), self.builds(ok, ok, ok, ok))
            self.assertEqual((r.returncode, asked), (1, 1), how)
            self.assertIn(f"Build (macOS Apple silicon): {how}", r.stdout)

    def test_three_builds_are_not_four_and_waiting_ends(self):
        ok = ("completed", "success")
        r, _ = self.wait(self.builds(ok, ok, ok), minutes="0")
        self.assertEqual(r.returncode, 1)
        self.assertIn("did not finish", r.stdout)

    def test_bad_arguments(self):
        r = subprocess.run(["bash", str(HERE / "wait-for-builds.sh")], capture_output=True, text=True, env={"PATH": os.environ["PATH"]})
        self.assertEqual(r.returncode, 2)


class StarvedBuilds(unittest.TestCase):
    """starved-builds.sh against the same stand-in gh."""

    MATRIX = [{"name": "macOS Apple silicon", "target": "aarch64-apple-darwin"}, {"name": "macOS Intel", "target": "x86_64-apple-darwin"}]

    GH = WaitForBuilds.GH

    def setUp(self):
        WaitForBuilds.setUp(self)

    def starved(self, jobs, matrix=None, *more):
        (self.d / "answers.json").write_text(json.dumps([jobs]))
        r = subprocess.run(["bash", str(HERE / "starved-builds.sh"), json.dumps(self.MATRIX if matrix is None else matrix), *more],
                           capture_output=True, text=True, env={
            "PATH": f"{self.d / 'bin'}:{os.environ['PATH']}", "GH_STATE": str(self.d), "GH_REPO": "someone/lake", "RUN_ID": "7"})
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(r.stdout.count("\n"), 1, "one line, or it cannot be a job output")
        return json.loads(r.stdout)

    def test_only_a_build_that_never_got_a_machine_is_listed(self):
        job = WaitForBuilds.job
        jobs = [job("Build and sign / Build (Windows x64)"),
                job("Build and sign / Build (Linux x64)", "completed", "starved"),      # not in this matrix
                job("Build and sign / Build (macOS Apple silicon)", "completed", "starved"),
                job("Build and sign / Build (macOS Intel)", "completed", "cancelled"),  # ran, then someone cancelled it
                job("Build and sign / Sign, manifest and checksums", "in_progress")]
        self.assertEqual(self.starved(jobs), [self.MATRIX[0]])
        self.assertEqual((self.d / "path").read_text(), "repos/someone/lake/actions/runs/7/jobs?per_page=100&filter=latest")
        # started by hand, release.yml's jobs carry no prefix
        self.assertEqual(self.starved([job("Build (macOS Intel)", "completed", "starved")]), [self.MATRIX[1]])

    def test_failed_builds_and_second_tries_are_not_listed(self):
        job = WaitForBuilds.job
        self.assertEqual(self.starved([job("Build (macOS Apple silicon)", "completed", "failure"),
                                       job("Build again (macOS Intel)", "completed", "starved"),
                                       job("Build (macOS Intel)")]), [])

    def test_each_try_is_asked_about_by_its_number(self):
        job = WaitForBuilds.job
        jobs = [job("Build and sign / Build (macOS Apple silicon)", "completed", "starved"),
                job("Build and sign / Build (macOS Intel)", "completed", "starved"),
                job("Build and sign / Build again (macOS Apple silicon)", "completed", "starved"),
                job("Build and sign / Build again (macOS Intel)"),
                job("Build and sign / Build, try 3 (macOS Apple silicon)", "completed", "starved")]
        self.assertEqual(self.starved(jobs), self.MATRIX)
        self.assertEqual(self.starved(jobs, None, "1"), self.MATRIX)
        self.assertEqual(self.starved(jobs, None, "2"), [self.MATRIX[0]])
        self.assertEqual(self.starved(jobs, None, "3"), [self.MATRIX[0]])
        self.assertEqual(self.starved(jobs, None, "4"), [])

    def test_bad_arguments(self):
        r = subprocess.run(["bash", str(HERE / "starved-builds.sh")], capture_output=True, text=True, env={"PATH": os.environ["PATH"]})
        self.assertEqual(r.returncode, 2)


class Signed(unittest.TestCase):
    """signed.sh against the same stand-in gh."""

    GH = WaitForBuilds.GH

    def setUp(self):
        WaitForBuilds.setUp(self)

    def signed(self, jobs):
        (self.d / "answers.json").write_text(json.dumps([jobs]))
        r = subprocess.run(["bash", str(HERE / "signed.sh")], capture_output=True, text=True, env={
            "PATH": f"{self.d / 'bin'}:{os.environ['PATH']}", "GH_STATE": str(self.d), "GH_REPO": "someone/lake", "RUN_ID": "7"})
        self.assertEqual(r.returncode, 0, r.stderr)
        return r.stdout

    def test_signed_although_a_first_try_got_no_machine(self):
        job = WaitForBuilds.job
        # 0.4.0: the cancelled first try made "Build and sign" a failure, and the release was not published
        jobs = [job("Build and sign / Build (macOS Apple silicon)", "completed", "starved"),
                job("Build and sign / Build again (macOS Apple silicon)"),
                job("Build and sign / Sign, manifest and checksums")]
        self.assertEqual(self.signed(jobs), "true\n")
        self.assertEqual((self.d / "path").read_text(), "repos/someone/lake/actions/runs/7/jobs?per_page=100&filter=latest")

    def test_not_signed(self):
        job = WaitForBuilds.job
        for sign in ([], [job("Build and sign / Sign, manifest and checksums", "completed", "failure")],
                     [job("Build and sign / Sign, manifest and checksums", "completed", "cancelled")],
                     [job("Build and sign / Sign, manifest and checksums", "in_progress")],
                     [job("Sign and send to TestFlight")]):
            self.assertEqual(self.signed([job("Build and sign / Build (Linux x64)"), *sign]), "false\n", sign)

    def test_bad_arguments(self):
        r = subprocess.run(["bash", str(HERE / "signed.sh")], capture_output=True, text=True, env={"PATH": os.environ["PATH"]})
        self.assertEqual(r.returncode, 2)


class RetryRelease(unittest.TestCase):
    """retry-release.yml's script against a stand-in gh: when a failed run is started again."""

    GH = r"""#!/usr/bin/env python3
import json, os, subprocess, sys
from pathlib import Path
S = Path(os.environ["GH_STATE"]); a = sys.argv[1:]
if a[1] == "-X":
    (S / "posted").write_text(" ".join(a[1:])); sys.exit(0)
assert a[1] == "repos/someone/lake/actions/runs/7/attempts/1/jobs?per_page=100", a[1]
sys.stdout.write(subprocess.run(["jq", "-r", a[a.index("--jq") + 1]], input=(S / "jobs.json").read_text(), capture_output=True, text=True, check=True).stdout)
"""

    def setUp(self):
        self.d = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.d)
        (self.d / "bin").mkdir()
        (self.d / "bin/gh").write_text(self.GH)
        (self.d / "bin/gh").chmod(0o755)
        text = (ROOT / ".github/workflows/retry-release.yml").read_text()
        run = text[text.index("        run: |\n") + 16:]
        (self.d / "retry.sh").write_text("set -euo pipefail\n" + textwrap.dedent(run))

    def retried(self, *jobs):
        (self.d / "jobs.json").write_text(json.dumps({"jobs": list(jobs)}))
        (self.d / "posted").unlink(missing_ok=True)
        r = subprocess.run(["bash", str(self.d / "retry.sh")], capture_output=True, text=True, env={
            "PATH": f"{self.d / 'bin'}:{os.environ['PATH']}", "GH_STATE": str(self.d), "GH_REPO": "someone/lake", "RUN": "7",
            "ATTEMPT": "1", "GITHUB_STEP_SUMMARY": str(self.d / "summary")})
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        posted = (self.d / "posted").read_text() if (self.d / "posted").exists() else ""
        self.assertIn(posted, ("", "-X POST repos/someone/lake/actions/runs/7/rerun-failed-jobs"))
        return bool(posted)

    def test_when_a_failed_release_run_is_started_again(self):
        job = WaitForBuilds.job
        p = "Build and sign / "
        starved = job(p + "Build (macOS Apple silicon)", "completed", "starved")
        sign, again = p + "Sign, manifest and checksums", p + "Build again (macOS Apple silicon)"
        # the second try starved as well, so nothing was signed
        self.assertTrue(self.retried(starved, job(again, "completed", "starved"), job(sign, "completed", "failure"),
                                     job("Publish", "completed", "skipped")))
        # built again, signed and published: only the first try is red
        self.assertFalse(self.retried(starved, job(again), job(sign), job("Publish / publish 0.3.0"),
                                      job("Publish / rollback ${{ inputs.version }}", "completed", "skipped"), job("Promote / promote 0.3.0")))
        # release.yml started by hand has nothing to publish
        self.assertFalse(self.retried(job("Build (macOS Intel)", "completed", "starved"), job("Build again (macOS Intel)"),
                                      job("Sign, manifest and checksums")))
        # signed, but the publishing did not happen: the rest of the run is still owed
        self.assertTrue(self.retried(starved, job(again), job(sign), job("Publish", "completed", "skipped")))
        # a build that ran and broke, or a failure elsewhere, is nobody's to retry
        self.assertFalse(self.retried(job(p + "Build (Linux x64)", "completed", "failure"), job(sign, "completed", "failure")))
        self.assertFalse(self.retried(job(p + "Build (Linux x64)"), job(sign, "completed", "failure")))

    def test_when_a_failed_testflight_run_is_started_again(self):
        job = WaitForBuilds.job
        build, send = "Build (iPhone app)", "Sign and send to TestFlight"
        # no Mac for the build, or none for the signing after it
        self.assertTrue(self.retried(job(build, "completed", "starved"), job(send, "completed", "skipped")))
        self.assertTrue(self.retried(job(build), job(send, "completed", "starved")))
        # the build broke, or Apple refused the upload: nobody's to retry
        self.assertFalse(self.retried(job(build, "completed", "failure"), job(send, "completed", "skipped")))
        self.assertFalse(self.retried(job(build), job(send, "completed", "failure")))


class Workflows(unittest.TestCase):
    """Rules the workflows must keep, read from their text."""

    def jobs(self, name: str) -> dict[str, str]:
        import re
        text = (ROOT / ".github/workflows" / name).read_text()
        body = text[text.index("\njobs:\n") + 7:]
        parts = re.split(r"(?m)^  ([A-Za-z0-9_-]+):\n", body)
        return dict(zip(parts[1::2], parts[2::2]))

    def test_every_action_is_pinned_to_a_commit(self):
        import re
        for wf in sorted((ROOT / ".github/workflows").glob("*.yml")):
            for line in wf.read_text().splitlines():
                m = re.match(r"\s*-?\s*uses:\s*(\S+)", line)
                if m and not m.group(1).startswith("./"):
                    self.assertRegex(m.group(1), r"@[0-9a-f]{40}$", f"{wf.name}: {line.strip()}")

    def test_only_jobs_that_build_nothing_get_the_release_key(self):
        holders = []
        for wf in ("release.yml", "feed.yml", "ci.yml", "cut-release.yml", "retry-release.yml"):
            text = (ROOT / ".github/workflows" / wf).read_text()
            self.assertRegex(text, r"(?m)^permissions:\n  contents: read$", f"{wf}: read-only unless a job says otherwise")
            for job, body in self.jobs(wf).items():
                # comments may name the key; steps may not
                body = "\n".join(l for l in body.splitlines() if not l.lstrip().startswith("#"))
                has_key = "secrets.TAURI_SIGNING_PRIVATE_KEY" in body
                in_env = "\n    environment: release\n" in body
                self.assertEqual(has_key, in_env, f"{wf} {job}: the key and the release environment go together")
                if has_key:
                    holders.append(f"{wf}:{job}")
                    for builder in ("build.sh", "cargo ", "tauri build", "rust-toolchain"):
                        self.assertNotIn(builder, body, f"{wf} {job} holds the release key and must not build")
                    self.assertIn("--ignore-scripts", body, f"{wf} {job}: no install scripts next to the key")
                if "build.sh" in body:
                    self.assertNotIn("contents: write", body, f"{wf} {job}: builds get a read-only token")
        self.assertEqual(holders, ["release.yml:sign", "feed.yml:rollback"])

    def test_only_the_job_that_pushes_the_release_commit_gets_the_deploy_key(self):
        holders = []
        for wf in sorted((ROOT / ".github/workflows").glob("*.yml")):
            for job, body in self.jobs(wf.name).items():
                body = "\n".join(l for l in body.splitlines() if not l.lstrip().startswith("#"))
                has_key = "secrets.CUT_RELEASE_DEPLOY_KEY" in body
                self.assertEqual(has_key, "\n    environment: cut-release\n" in body,
                                 f"{wf.name} {job}: the deploy key and the cut-release environment go together")
                if has_key:
                    holders.append(f"{wf.name}:{job}")
                    # it can push to main: it runs git, and nothing that came from the repository
                    for runs in ("python", "cargo ", "pnpm", "npm ", "scripts/", "build.sh"):
                        self.assertNotIn(runs, body, f"{wf.name} {job} holds the deploy key and must only run git")
        self.assertEqual(holders, ["cut-release.yml:cut"])

    def test_only_the_job_that_builds_nothing_gets_the_app_store_key(self):
        holders = []
        for wf in sorted((ROOT / ".github/workflows").glob("*.yml")):
            for job, body in self.jobs(wf.name).items():
                body = "\n".join(l for l in body.splitlines() if not l.lstrip().startswith("#"))
                has_key = "secrets.TESTFLIGHT_" in body
                self.assertEqual(has_key, "\n    environment: testflight\n" in body,
                                 f"{wf.name} {job}: the signing certificate, the upload key and the testflight environment go together")
                if has_key:
                    holders.append(f"{wf.name}:{job}")
                    # it can sign as the team and upload: it runs Apple's export of a finished app, and nothing from the repository
                    for runs in ("actions/checkout", "cargo ", "rustup", "xcodegen", "brew ", "pnpm", "python", "swift ",
                                 "xcodebuild archive", "xcodebuild build", "run: scripts/", "run: apps/"):
                        self.assertNotIn(runs, body, f"{wf.name} {job} holds the certificate and the upload key and must not build")
        self.assertEqual(holders, ["ios-testflight.yml:sign"])

    def test_the_upload_key_is_never_asked_for_more_than_a_developer_may(self):
        sign = "\n".join(l for l in self.jobs("ios-testflight.yml")["sign"].splitlines() if not l.lstrip().startswith("#"))
        # letting Apple make certificates and profiles ("cloud signing") needs an Admin key: signing is by hand instead
        self.assertNotIn("-allowProvisioningUpdates", sign)
        self.assertIn("<key>signingStyle</key><string>manual</string>", sign)
        self.assertNotIn("automatic", sign)
        # the certificate's keychain and the key's file do not outlive the step
        self.assertIn("security delete-keychain", sign)
        self.assertIn("trap tidy EXIT", sign)
        # what the job reads is what the setup script stores, no more and no less
        stored = re.findall(r"gh secret set (TESTFLIGHT_\w+)", (HERE / "setup-testflight.sh").read_text())
        self.assertEqual(sorted(set(re.findall(r"secrets\.(TESTFLIGHT_\w+)", sign))), sorted(stored))
        self.assertEqual(len(stored), 7)

    def test_the_iphone_build_is_started_by_hand_holds_nothing_and_costs_nothing(self):
        import re
        text = (ROOT / ".github/workflows/ios-testflight.yml").read_text()
        self.assertRegex(text, r"(?m)^permissions:\n  contents: read$")
        # only someone who may write to the repository starts it; a pull request cannot
        head = text[text.index("\non:\n"):text.index("\npermissions:\n")]
        self.assertEqual(re.findall(r"(?m)^  (\w+):", head), ["workflow_dispatch"])
        jobs = self.jobs("ios-testflight.yml")
        self.assertEqual(list(jobs), ["build", "sign"])
        build = "\n".join(l for l in jobs["build"].splitlines() if not l.lstrip().startswith("#"))
        for held in ("secrets.", "environment:", "contents: write", "github.token", "GITHUB_TOKEN"):
            self.assertNotIn(held, build, "the build runs every dependency's code and holds nothing")
        self.assertIn("persist-credentials: false", build)
        # the workflow's logs and files are public: a person's clips never go into a build
        self.assertIn("rm -rf apps/ios/DemoClips", build)
        self.assertIn("-iname '*.drp'", build)
        # standard runners are free for a public repository; larger ones (-large, -xlarge) are billed
        self.assertEqual(re.findall(r"(?m)^    runs-on: (.+)$", text), ["macos-26", "macos-26"])
        self.assertIn("needs: build", jobs["sign"])

    def test_a_release_is_built_only_by_the_workflows_that_check_the_tag(self):
        # a pushed tag starts nothing: cut-release.yml calls release.yml itself, so one push cannot build twice
        text = (ROOT / ".github/workflows/release.yml").read_text()
        head = text[text.index("\non:\n"):text.index("\npermissions:\n")]
        self.assertNotIn("push:", head)
        self.assertIn("workflow_call:", head)
        cut = self.jobs("cut-release.yml")
        self.assertIn("uses: ./.github/workflows/release.yml", cut["release"])
        for job in ("publish", "promote"):
            self.assertIn("uses: ./.github/workflows/feed.yml", cut[job])
        self.assertIn("needs: [plan, release, signed]", cut["publish"], "nothing is published before it is signed")

    def test_the_sign_job_is_approved_early_and_signs_late(self):
        jobs = self.jobs("release.yml")
        sign = jobs["sign"]
        # it does not wait for the builds through `needs`, so its approval is asked for when they start
        self.assertIn("\n    needs: prepare\n", "\n" + sign)
        steps = sign[sign.index("    steps:\n"):]
        wait, key = steps.index("scripts/release/wait-for-builds.sh 4"), steps.index("secrets.TAURI_SIGNING_PRIVATE_KEY")
        self.assertLess(wait, steps.index("download-artifact"), "nothing is fetched before the builds are done")
        self.assertLess(wait, key, "nothing is signed before the builds are done")
        self.assertIn("actions: read", sign)
        # the number it waits for is the number of builds there are
        lists = dict(re.findall(r"(?m)^            echo '(builds|mac)=(\[.*\])'$", jobs["prepare"]))
        self.assertEqual(sum(len(json.loads(v)) for v in lists.values()), 4)
        for job, key in (("build", "builds"), ("build-mac", "mac-builds")):
            self.assertRegex(jobs[job], r"(?m)^    name: Build \(", f"{job}: wait-for-builds.sh finds builds by this name")
            self.assertIn("include: ${{ fromJSON(needs.prepare.outputs.%s) }}" % key, jobs[job])

    def test_a_build_without_a_machine_is_tried_four_times_under_the_same_approval(self):
        jobs = self.jobs("release.yml")
        lookers = ("starved", "starved-2", "starved-3")
        for n, looker in enumerate(lookers, 1):
            body = jobs[looker]
            # a run someone cancelled leaves builds that look starved: nothing is built after a cancel
            self.assertIn("if: ${{ !cancelled() && ", body)
            self.assertNotIn("secrets.", body)
            self.assertNotIn("environment:", body)
            self.assertIn(f"\n      TRY: {n}\n", body, "it looks at the try before the one it starts")
            # the same steps, not a copy that can drift
            self.assertIn("\n    steps: &starved_steps\n" if n == 1 else "\n    steps: *starved_steps\n", body, looker)
        self.assertIn("needs: [prepare, build, build-mac]", jobs["starved"])
        self.assertIn("needs: [prepare, starved, build-again, build-mac-again]", jobs["starved-2"])
        self.assertIn("needs: [prepare, starved-2, build-again-2, build-mac-again-2]", jobs["starved-3"])
        # tries 3 and 4 are looked for whenever the try before was started at all. How a pair of
        # builds ended is not asked: with one built and one starved (0.5.0) it read as neither
        # failed nor cancelled, try 3 never started, and signing needed a second approval.
        for looker, before in (("starved-2", "starved"), ("starved-3", "starved-2")):
            self.assertIn("    if: ${{ !cancelled() && needs.%s.result == 'success' && (needs.%s.outputs.builds != '[]' "
                          "|| needs.%s.outputs.mac-builds != '[]') }}\n" % (before, before, before), jobs[looker])
            self.assertNotRegex(jobs[looker], r"needs\.build[a-z0-9-]*\.result", looker)
        self.assertRegex(jobs["starved-2"], r"(?m)^    name: Which builds got no machine, after try 2$")
        self.assertRegex(jobs["starved-3"], r"(?m)^    name: Which builds got no machine, after try 3$")

        def rest(body):
            head = body[:body.index("    steps:")]
            return [l for l in head.splitlines() if l.strip() and not l.lstrip().startswith("#")
                    and not re.match(r"    (name|needs|if): |        include: ", l)]
        tries = 1
        for suffix, looker, name in (("", "starved", "Build again"), ("-2", "starved-2", "Build, try 3"), ("-3", "starved-3", "Build, try 4")):
            tries += 1
            for first, key, steps in (("build", "builds", "build_steps"), ("build-mac", "mac-builds", "mac_steps")):
                a, b = jobs[first], jobs[f"{first}-again{suffix}"]
                self.assertRegex(b, rf"(?m)^    name: {name} \(", "wait-for-builds.sh and starved-builds.sh find tries by this name")
                # the same steps, not a copy that can drift
                self.assertIn(f"\n    steps: &{steps}\n", a)
                self.assertIn(f"\n    steps: *{steps}\n", b, first + suffix)
                self.assertNotIn("\n      - ", b, first + suffix)
                self.assertIn(f"needs: [prepare, {looker}]", b)
                self.assertIn("include: ${{ fromJSON(needs.%s.outputs.%s) }}" % (looker, key), b)
                self.assertIn("if: ${{ !cancelled() && needs.%s.result == 'success' && needs.%s.outputs.%s != '[]' }}" % (looker, looker, key), b)
                # and the same rights: what is above the steps differs only in name, needs, if and the list
                self.assertEqual(rest(a), rest(b))
        # the sign job waits for as many tries as there are, and still for nothing through `needs`
        self.assertIn(f"\n          TRIES: {tries}\n", jobs["sign"])
        self.assertIn("\n    needs: prepare\n", "\n" + jobs["sign"])
        self.assertEqual(sorted(j for j in jobs if "again" in j or "starved" in j),
                         sorted([*lookers, *(f"{f}-again{x}" for f in ("build", "build-mac") for x in ("", "-2", "-3"))]))

    def test_cut_release_publishes_what_was_signed_whatever_became_of_a_first_try(self):
        # a starved first try stays in the run as a cancelled job, so "Build and sign" as a whole is not a success
        release = (ROOT / ".github/workflows/release.yml").read_text()
        self.assertIn("        value: ${{ jobs.sign.outputs.signed }}\n", release)
        sign = self.jobs("release.yml")["sign"]
        self.assertIn("      signed: ${{ steps.upload.outputs.signed }}\n", sign)
        upload = sign[sign.index("        id: upload\n"):sign.index("      - name: Summary")]
        self.assertTrue(upload.rstrip().endswith('echo "signed=true" >> "$GITHUB_OUTPUT"'), "said last, after the upload")
        # GitHub hands on no output of a called workflow that failed, and one with a starved first
        # try has: 0.4.0 was signed and not published. So a job asks for the sign job itself.
        cut = self.jobs("cut-release.yml")
        self.assertNotIn("needs.release.outputs", (ROOT / ".github/workflows/cut-release.yml").read_text())
        signed = cut["signed"]
        self.assertIn("needs: [plan, release]", signed)
        self.assertIn("if: ${{ !cancelled() && needs.release.result != 'skipped' }}", signed)
        self.assertIn("      actions: read\n", signed)
        self.assertNotIn("secrets.", signed)
        self.assertNotIn("environment:", signed)
        self.assertIn('run: echo "signed=$(scripts/release/signed.sh)" >> "$GITHUB_OUTPUT"', signed)
        self.assertIn("needs: [plan, release, signed]", cut["publish"])
        self.assertIn("if: ${{ !cancelled() && needs.signed.outputs.signed == 'true' }}", cut["publish"])
        self.assertIn("if: ${{ !cancelled() && needs.publish.result == 'success' && inputs.channel == 'stable' }}", cut["promote"])

    def test_a_called_workflow_that_reads_secrets_is_passed_them(self):
        # GitHub hands a called workflow an empty string for every secret its caller does not
        # pass, without an error (0.2.0's sign job got no key that way)
        for wf in sorted((ROOT / ".github/workflows").glob("*.yml")):
            for job, body in self.jobs(wf.name).items():
                m = re.search(r"\n    uses: \./\.github/workflows/(\S+)\n", "\n" + body)
                if not m:
                    continue
                called = (ROOT / ".github/workflows" / m.group(1)).read_text()
                reads = [j for j, b in self.jobs(m.group(1)).items()
                         if "secrets." in "\n".join(l for l in b.splitlines() if not l.lstrip().startswith("#"))]
                # feed.yml reads secrets only in rollback, which is never called: it needs the action it is given
                if m.group(1) == "feed.yml" and reads == ["rollback"] and "action: rollback" not in body:
                    self.assertIn("if: inputs.action == 'rollback'", self.jobs("feed.yml")["rollback"])
                    continue
                if reads:
                    self.assertIn("\n    secrets: inherit\n", body, f"{wf.name} {job} calls {m.group(1)}, whose {reads} read secrets")
                self.assertIn("workflow_call:", called)

    @staticmethod
    def permissions(block: str, indent: str) -> dict[str, str] | None:
        m = re.search(rf"(?m)^{indent}permissions:\n((?:{indent}  \S.*\n)+)", block)
        return dict(l.strip().split(": ") for l in m.group(1).splitlines()) if m else None

    def test_a_called_workflow_asks_for_no_more_than_its_caller_grants(self):
        # otherwise GitHub refuses to start the run at all, with no job and no message
        # (Cut release for 0.2.1: the sign job asked for actions: read, its caller granted contents only)
        rank = {"none": 0, "read": 1, "write": 2}
        calls = 0
        for wf in sorted((ROOT / ".github/workflows").glob("*.yml")):
            text = wf.read_text()
            for job, body in self.jobs(wf.name).items():
                m = re.search(r"(?m)^    uses: \./\.github/workflows/(\S+)$", body)
                if not m:
                    continue
                calls += 1
                granted = self.permissions(body, "    ") or self.permissions(text, "")
                self.assertIsNotNone(granted, f"{wf.name} {job}: say what the called workflow may do")
                called = (ROOT / ".github/workflows" / m.group(1)).read_text()
                default = self.permissions(called, "") or {}
                for cjob, cbody in self.jobs(m.group(1)).items():
                    asks = self.permissions(cbody, "    ") or default
                    for scope, level in asks.items():
                        self.assertLessEqual(rank[level], rank[granted.get(scope, "none")],
                                             f"{wf.name} {job} grants {granted}, but {m.group(1)} {cjob} asks for {scope}: {level}")
        self.assertEqual(calls, 3, "cut-release.yml calls release.yml once and feed.yml twice")

    def test_no_expression_is_pasted_into_a_script(self):
        # ${{ }} inside `run:` is text substitution into a shell script; values go through env instead
        import re
        for wf in sorted((ROOT / ".github/workflows").glob("*.yml")):
            in_run, indent = False, 0
            for n, line in enumerate(wf.read_text().splitlines(), 1):
                m = re.match(r"(\s*)(- )?run:\s*(.*)", line)
                if m:
                    in_run, indent = True, len(m.group(1)) + (2 if m.group(2) else 0)
                    self.assertNotIn("${{", m.group(3), f"{wf.name}:{n}")
                    continue
                if in_run:
                    if line.strip() and len(line) - len(line.lstrip()) <= indent:
                        in_run = False
                    else:
                        self.assertNotIn("${{", line, f"{wf.name}:{n}")

if __name__ == "__main__":
    unittest.main(verbosity=2)
