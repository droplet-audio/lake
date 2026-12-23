import assert from "node:assert/strict";
import { test } from "node:test";
import { byModel, freshName, fromGroups, madeNames, missing, needsBrackets, phrasesOf, sayAct, sayCond, sayThen, spokenLength, suggestTitle, takes, toGroups, use, wire } from "../src/lib/rules.ts";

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
  assert.equal(sayCond(cond("duration", "gt", "5m"), LABELS).lead, "The clip length is longer than");
});

test("a label that is gone and a test the form does not offer are still said", () => {
  assert.deepEqual(sayCond(cond("labels", "has", "shopping"), LABELS).chips, [{ text: "shopping", label: "shopping" }]);
  assert.equal(sayCond(cond("words", "gt", "40"), LABELS).lead, "words gt");
  assert.equal(sayCond(cond("tags", "has", "idea"), LABELS).lead, "The tag is");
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

test("a rule without a name is named after what it does, with brackets where an or needs them", () => {
  const buy = cond("text", "any_of", "buy");
  const reminder = cond("labels", "has", "reminder");
  const short = cond("duration", "lt", "2m");
  const rule = { id: "", title: "", groups: [[buy], [reminder]], then: [act("note.append", { note: "Shopping" })] };
  assert.equal(suggestTitle(rule, LABELS), "The words contain “buy” or the label is Reminder: add to the note “Shopping”");
  assert.equal(
    suggestTitle({ ...rule, groups: [[buy], [reminder, short]] }, LABELS),
    "The words contain “buy” or (the label is Reminder and the clip length is shorter than 2 minutes): add to the note “Shopping”",
  );
  assert.equal(suggestTitle({ ...rule, groups: [] }, LABELS), "Add to the note “Shopping”");
});

test("and binds tighter than or: a row of joined tests and its groups are the same thing", () => {
  const rows = [
    { join: "and", cond: "a" },
    { join: "and", cond: "b" },
    { join: "or", cond: "c" },
    { join: "and", cond: "d" },
    { join: "or", cond: "e" },
  ];
  const groups = [["a", "b"], ["c", "d"], ["e"]];
  assert.deepEqual(toGroups(rows), groups);
  assert.deepEqual(fromGroups(groups), rows);
  // the first test joins nothing, whatever it says
  assert.deepEqual(toGroups([{ join: "or", cond: "a" }]), [["a"]]);
  assert.deepEqual(toGroups([]), []);
  assert.equal(needsBrackets(groups), true);
  assert.equal(needsBrackets([["a"], ["b"]]), false);
  assert.equal(needsBrackets([["a", "b"]]), false);
});

test("a rule cannot be saved with nothing to do or an empty field", () => {
  const rule = { id: "", title: "", groups: [[cond("text", "any_of", "buy")]], then: [act("needs-you.add")] };
  assert.equal(missing(rule), null);
  assert.equal(missing({ ...rule, then: [] }), "Pick what the rule should do.");
  assert.equal(missing({ ...rule, groups: [[cond("text", "any_of")]] }), "Fill in the empty field.");
  assert.equal(missing({ ...rule, then: [act("label.add", { label: " " })] }), "Fill in the empty field.");
});

test("phrases are split at commas and empty ones dropped", () => {
  assert.deepEqual(phrasesOf(" note to self, , remember this,"), ["note to self", "remember this"]);
});

test("steps that make something are named without the person naming anything", () => {
  const then = wire([act("anthropic.ask", { prompt: "Find deals." }), act("openai.ask", { prompt: "Shorter." }), act("needs-you.add")]);
  assert.equal(then[0].args.into, "claude");
  assert.equal(then[1].args.into, "chatgpt");
  assert.equal(wire([act("openai.ask", { prompt: "a" }), act("openai.ask", { prompt: "b" })])[1].args.into, "chatgpt2");
  assert.deepEqual(then[2], act("needs-you.add"));
  // a name the rule already has is kept
  assert.equal(wire([act("anthropic.ask", { prompt: "x", into: "deals" })])[0].args.into, "deals");
});

test("the ask steps read as plain sentences, and a value says which model filled it", () => {
  assert.equal(sayThen([{ ...act("anthropic.ask", { prompt: "x" }), flags: { search: true } }, act("openai.ask", { prompt: "x" })], LABELS), "Ask Claude with a web search and ask ChatGPT");
  assert.equal(sayThen([{ ...act("openai.ask", { prompt: "x" }), flags: { search: true } }], LABELS), "Ask ChatGPT with a web search");
  assert.equal(missing({ id: "", title: "t", groups: [], then: [act("anthropic.ask", { prompt: " " })] }), "Fill in the empty field.");
  assert.equal(missing({ id: "", title: "t", groups: [], then: [act("openai.ask", { prompt: " " })] }), "Fill in the empty field.");
  assert.deepEqual([byModel("chatgpt"), byModel("claude"), byModel("rule"), byModel(undefined)], ["ChatGPT", "Claude", null, null]);
});

test("Change title and Add to memory take the response above them", () => {
  const then = wire([act("title.set"), act("openai.ask", { prompt: "x" }), act("title.set", { title: "old" }), act("memory.add")]);
  // nothing above the first one to take
  assert.deepEqual(then[0].args, {});
  assert.deepEqual(then[2].args, { title: "{{ chatgpt.title }}" });
  assert.deepEqual(then[3].args, { title: "{{ chatgpt.title }}", text: "{{ chatgpt }}" });
  assert.equal(missing({ id: "", title: "t", groups: [], then: [then[0]] }), "Put an Ask Claude or Ask ChatGPT step above it: it uses that step’s response.");
  assert.equal(missing({ id: "", title: "t", groups: [], then: then.slice(1) }), null);
  assert.equal(sayThen(then.slice(1), LABELS), "Ask ChatGPT and change the title and add it to the memory");
});

test("each response is called after the service that wrote it, and a rule made before keeps its names", () => {
  const then = [act("anthropic.ask", { prompt: "a", into: "report" }), act("label.add", { label: "idea" }), act("openai.ask", { prompt: "b" }), act("anthropic.ask", { prompt: "c" })];
  assert.deepEqual(madeNames(then), ["Claude response", "", "ChatGPT response", "Claude response 2"]);
  // the name a new step gets is free in the rule, and stays the step's own when another is removed
  assert.equal(freshName(then, "anthropic.ask"), "claude");
  assert.equal(freshName([...then, act("anthropic.ask", { prompt: "d", into: "claude" })], "anthropic.ask"), "claude2");
  assert.equal(freshName(then, "label.add"), "");
});

test("a step that keeps a response uses the one the person chose, else the one just above", () => {
  const asks = [act("anthropic.ask", { prompt: "a", into: "claude" }), act("openai.ask", { prompt: "b", into: "chatgpt" })];
  // nothing chosen: the nearest above
  let then = wire([...asks, act("memory.add")]);
  assert.equal(takes(then[2]), "chatgpt");
  // chosen: kept, for the title and the text alike
  then = wire([...asks, use(act("memory.add"), "claude"), use(act("title.set"), "claude")]);
  assert.deepEqual(then[2].args, { title: "{{ claude.title }}", text: "{{ claude }}" });
  assert.deepEqual(then[3].args, { title: "{{ claude.title }}" });
  // a choice that is no longer above the step falls back to the nearest
  then = wire([asks[1], use(act("memory.add"), "claude")]);
  assert.equal(takes(then[1]), "chatgpt");
  then = wire([use(act("title.set"), "chatgpt"), asks[1]]);
  assert.equal(takes(then[0]), null);
});
