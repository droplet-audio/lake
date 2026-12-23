// Setting a connection up: what has to be true before a screen lets the person go on.

/**
 * The key screen is done when Lake has a key that works: the one already in
 * the keychain when nothing new was pasted (it is tried again when setup
 * finishes), or a pasted one that was checked.
 */
export function keyStepDone({ kept, pasted, checked }: { kept: boolean; pasted: string; checked: boolean }): boolean {
  return checked || (kept && pasted.trim() === "");
}
