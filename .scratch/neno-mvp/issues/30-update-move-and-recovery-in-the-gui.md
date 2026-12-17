# 30: Update, Move and recovery in the GUI

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** The Update decisions from the client core become prompts and commands, so upgrading neno never strands Sessions and the user stays in control of when a Host changes.

**Blocked by:** 17 (Update neno-server while Sessions keep their Release), 18 (Move, and Recovery onto the newest Release), 25 (Title bar and Tabs), command-palette 02 (The command palette)

**Status:** ready-for-agent

- [ ] Connecting to a Host with an older Release shows the Update prompt once per Host per Client release, with 'don't ask again for this Host'.
- [ ] An 'Update neno-server' command is in the command palette.
- [ ] A Host below the Client's floor shows 'Update required', with its older Sessions listed but not attachable.
- [ ] A Session on an older Release offers 'Move to <release>', with a confirmation that its programs will end.
- [ ] An older Client labels newer Sessions 'needs neno X or newer'.
