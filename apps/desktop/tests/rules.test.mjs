import assert from "node:assert/strict";
import { test } from "node:test";
import { missing, phrasesOf, sayAct, sayCond, sayThen, spokenLength, suggestTitle } from "../src/lib/rules.ts";

const LABELS = [
  { id: "reminder", name: "Reminder" },
  { id: "notes-to-self", name: "Notes to self" },
];
const cond = (field, op, ...values) => ({ field, op, values });
const act = (action, args = {}) => ({ action, args });

test("a test reads as a lead-in and its values, a label by its name and colour", () => {
  assert.deepEqual(sayCond(cond("labels", "has", "reminder"), LABELS), {
    lead: "The label is",
    chips: [{ text: "Reminder", label: "reminder" }],
  });
  assert.deepEqual(sayCond(cond("text", "any_of", "note to self", "remember this"), LABELS), {
    lead: "The words contain",
    chips: [{ text: "“note to self”" }, { text: "“remember this”" }],
  });
  assert.deepEqual(sayCond(cond("duration", "gt", "5m"), LABELS).chips, [{ text: "5 minutes" }]);
  assert.deepEqual(sayCond(cond("source", "is", "droplet"), LABELS).chips, [{ text: "your Droplet" }]);
});

test("a label that is gone and a test the form does not offer are still said", () => {
  assert.deepEqual(sayCond(cond("labels", "has", "shopping"), LABELS).chips, [{ text: "shopping", label: "shopping" }]);
  assert.equal(sayCond(cond("words", "gt", "40"), LABELS).lead, "words gt");
});

test("a length is said in words and left alone when it is not one", () => {
  assert.equal(spokenLength("1m"), "1 minute");
  assert.equal(spokenLength("90s"), "90 seconds");
  assert.equal(spokenLength("45"), "45 seconds");
  assert.equal(spokenLength("2h"), "2 hours");
  assert.equal(spokenLength("soon"), "soon");
});

test("actions read as one phrase", () => {
  assert.equal(sayAct(act("label.add", { label: "notes-to-self" }), LABELS), "Label it Notes to self");
  assert.equal(sayAct(act("needs-you.add"), LABELS), "Show in Needs you");
  assert.equal(sayAct(act("mail.send"), LABELS, "Send a mail"), "Send a mail");
  assert.equal(
    sayThen([act("tag.add", { tag: "idea" }), act("note.append", { note: "Ideas" })], LABELS),
    "Tag it idea and add to the note “Ideas”",
  );
});

test("a rule without a name is named after what it does", () => {
  const rule = { id: "", title: "", any: true, conds: [cond("text", "any_of", "buy"), cond("labels", "has", "reminder")], then: [act("note.append", { note: "Shopping" })] };
  assert.equal(suggestTitle(rule, LABELS), "The words contain “buy” or the label is Reminder: add to the note “Shopping”");
  assert.equal(suggestTitle({ ...rule, conds: [] }, LABELS), "Add to the note “Shopping”");
});

test("a rule cannot be saved with nothing to do or an empty field", () => {
  const rule = { id: "", title: "", any: false, conds: [cond("text", "any_of", "buy")], then: [act("needs-you.add")] };
  assert.equal(missing(rule), null);
  assert.equal(missing({ ...rule, then: [] }), "Pick what the rule should do.");
  assert.equal(missing({ ...rule, conds: [cond("text", "any_of")] }), "Fill in the empty field.");
  assert.equal(missing({ ...rule, then: [act("label.add", { label: " " })] }), "Fill in the empty field.");
});

test("phrases are split at commas and empty ones dropped", () => {
  assert.deepEqual(phrasesOf(" note to self, , remember this,"), ["note to self", "remember this"]);
});
