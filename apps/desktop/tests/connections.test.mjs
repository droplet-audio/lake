import assert from "node:assert/strict";
import { test } from "node:test";
import { keyStepDone } from "../src/lib/connections.ts";

test("setup goes on with the key Lake already has, and a pasted key must be checked first", () => {
  // editing a connection whose key is in the keychain: nothing to paste, nothing to check
  assert.equal(keyStepDone({ kept: true, pasted: "", checked: false }), true);
  assert.equal(keyStepDone({ kept: true, pasted: "   ", checked: false }), true);
  // a new key replaces it only once it was tried
  assert.equal(keyStepDone({ kept: true, pasted: "sk-new", checked: false }), false);
  assert.equal(keyStepDone({ kept: true, pasted: "sk-new", checked: true }), true);
  // no key yet, or one that is gone from the keychain: paste and check
  assert.equal(keyStepDone({ kept: false, pasted: "", checked: false }), false);
  assert.equal(keyStepDone({ kept: false, pasted: "sk-first", checked: false }), false);
  assert.equal(keyStepDone({ kept: false, pasted: "sk-first", checked: true }), true);
});
