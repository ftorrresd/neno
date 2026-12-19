# Changes in the Panel

Status: ready-for-agent

The last spec of this design session, after `files-panel`. It uses the vocabulary in GLOSSARY.md (Panel, Changes, Working directory) and follows ADR 0021.

## Problem Statement

When my coding agent has changed files on a Host, reviewing them means running `git diff` in the terminal: one long unified stream, no list of files, no side-by-side view, and nothing to fold away. Comparing my branch with `origin/main` means remembering `git diff` syntax. Copying a hunk for the agent loses which file and lines it came from.

## Solution

**Changes** shows, in the Panel, the differences between two states of the repository holding the visible Tab's working directory.

- **Choosing what to compare:** two fields, as in GitHub's compare. Each takes the working tree, staged changes, `HEAD`, a local or remote branch, a tag or a commit. The default is `HEAD` → working tree.
- **Layout:** a tree of changed files, grouped by directory, sits beside every file's diff. Controls collapse or expand everything, switch between unified and side-by-side, and wrap words.
- **Which files:** gitignored files never show, and untracked ones do.
- **Copying:** right-click copies a file's path, or the selected lines with a reference to them.
- **Read-only:** Changes reads the Host's repository with the Host's own `git` and never changes it.

## User Stories

1. As a user, I want Changes in the Panel next to my shell, so that I can review my agent's work while it runs.
2. As a user, I want Ctrl+Shift+G, or Changes in the menu, to toggle it, so that reviewing is one key away.
3. As a user, I want Changes to use the repository holding the visible Tab's working directory, following `cd`, so that I never point it at a repository myself.
4. As a user in a subdirectory, I want only the changes under that directory by default, with a "Whole repository" switch, so that a monorepo stays readable.
5. As a user outside any repository, I want to be told "not a git repository", so that an empty Panel doesn't puzzle me.
6. As a user whose Host has no `git`, I want to be told `git` isn't installed on that Host, so that I know why.
7. As a user, I want two fields, base and compare, so that I choose exactly what to compare.
8. As a user, I want each field to offer the working tree, staged changes, `HEAD`, local branches, remote branches, tags, or a commit I type, so that any comparison I need is possible.
9. As a user, I want `HEAD` → working tree as the default, so that "what have I (or my agent) changed?" needs no choices.
10. As a user, I want a button that swaps the two fields, so that I can reverse a comparison.
11. As a user, I want a typed commit checked as I type, so that a typo is caught before a comparison runs.
12. As a user comparing two branches, I want to see what the compare side changed since it split from the base, as GitHub's compare does, so that other people's work on the base doesn't drown mine.
13. As a user, I want a switch for a direct comparison of the two branches, so that I can see every difference when I need to.
14. As a user, I want remote branches compared as of my last fetch, with nothing fetched for me, so that Changes never touches the network or the repository.
15. As a user, I want untracked files, hidden ones included, shown as added, so that new files my agent created aren't missed.
16. As a user, I want gitignored files never shown, so that build output stays out of the way.
17. As a user, I want a tree of changed files grouped by directory and subdirectory, with +/− counts, so that I see the shape of a change.
18. As a user, I want clicking a file in the tree to jump to its diff, so that I can focus on one file.
19. As a user, I want every file's diff stacked, each collapsible, so that I can read straight through or skip.
20. As a user, I want "Collapse all" and "Expand all", so that I can fold a big change in one step.
21. As a user, I want unified or side-by-side diffs, so that I choose how to read them.
22. As a user, I want word wrap on or off, so that long lines are readable either way.
23. As a user, I want diffs syntax-highlighted in the Window's Theme, so that code reads like code.
24. As a user, I want renames shown as `old → new`, and mode changes noted, so that moves don't look like deletions and additions.
25. As a user, I want a file with more than 1,000 changed lines to start collapsed, so that a lockfile doesn't swamp the view.
26. As a user, I want binary files listed with their old and new sizes and no diff, so that I know they changed.
27. As a user, I want my layout choices (unified or side-by-side, wrap, whole repository, direct comparison) remembered between runs, so that I set them once.
28. As a user, I want Changes refreshed each time my shell shows a prompt, and with a refresh button, so that it keeps up with my agent.
29. As a user, I want refreshing to keep which files I collapsed and where I'm scrolled, so that a refresh doesn't lose my place.
30. As a user, I want right-click → "Copy path" and "Copy relative path" on a changed file, so that I can hand it to my shell or agent.
31. As a user, I want "Copy with reference" on a selection to copy the file, the lines, the comparison and the text with its `+`/`−` markers, so that my agent sees exactly which change I mean.
32. As a user in side-by-side view, I want a selection in the left column cited with the base's line numbers and one in the right column with the comparison's, so that the reference matches what I selected.
33. As a user in unified view, I want a selection cited with the comparison's line numbers, plus the base's when it includes removed lines, so that deletions are referenced too.
34. As a user, I want my git config and `.gitattributes` respected, textconv included, so that Changes shows what `git diff` would.
35. As a user, I want Changes never to take git's locks, so that it can't get in the way of a `git commit` running in my shell.
36. As a user on the Local Host, I want Changes to work the same, with my local `git`, so that local repositories are reviewed the same way.
37. As a user, I want switching to a Tab in another repository to reset the fields to `HEAD` → working tree, while switching back within the same repository keeps them, so that a comparison never applies to the wrong repository.

## Implementation Decisions

- **New bridge requests** belong to this Client's Release (ADR 0021), are announced as a capability, and are added to the schema without renumbering:
  - **The repository's refs:** given a directory, the repository root, the current branch, local branches, remote-tracking branches and tags. These fill the fields' suggestions.
  - **A comparison:**
    - **Request:** a directory, a base, a compare, a scope (under the working directory, or the whole repository) and whether two commits are compared from their merge base.
    - **Response:** per changed file, its old and new paths, its status (added, modified, deleted, renamed, copied, type change, binary), its +/− counts and modes, and its hunks with line numbers on both sides.
    - **Size:** responses stream in frames within the 1 MiB limit. A file over 1,000 changed lines comes without hunks until it is expanded, and a total cap stops a runaway comparison with a notice.
  - **Checking a typed commit:** `git rev-parse --verify`.
- **How git is run on the Host:**
  - read-only, with `GIT_OPTIONAL_LOCKS=0`, no pager, no prompts and no colour;
  - `--no-ext-diff` so the output parses; textconv and `.gitattributes` apply;
  - rename detection on.

  Staged changes use the index (`--cached`). When the compare side is the working tree, untracked, non-ignored files (`--others --exclude-standard`) are added as new files. Branch against branch compares from the merge base by default (`A...B`), and the direct switch compares the two directly (`A B`). Nothing ever fetches.
- **Fields:** base on the left, compare on the right, each a text field with suggestions. "Working tree" and "Staged" are fixed entries, followed by the refs, and any text that passes the verify check is accepted. A swap button reverses them. The fields stay while the visible Tab is in the same repository, and reset to `HEAD` → working tree in another repository.
- **Layout:**
  - **Changed files:** a collapsible tree grouped by directory, with +/− counts and status marks. Clicking a file scrolls to its diff.
  - **Diffs:** stacked, each with a header (path, rename, mode, counts) and a fold control.
  - **Controls:** collapse all, expand all, unified or side-by-side, word wrap, whole repository, and direct comparison when both sides are commits. The Workspace state keeps them.
  - **Large and binary files:** a file over 1,000 changed lines starts folded. Binary files show their old and new sizes.
  - **Highlighting:** lines are syntax-highlighted with the `files-panel` highlighter, in the Window's Theme colours, with added and removed backgrounds taken from the Theme.
- **Refreshing:** at each prompt of the visible Tab's shell and with the refresh button. Folds and the scroll position are kept by path.
- **Copy with reference** writes:

      <path relative to the working directory>:<first>[-<last>] (<base> → <compare>)
      ```diff
      <the selected lines, with their +, - and space markers>
      ```

  - **Side-by-side:** a selection in the left column cites the base's line numbers, and one in the right column the comparison's.
  - **Unified:** it cites the comparison's lines, followed by `, was <first>[-<last>]` from the base when the selection includes removed lines.
  - **Copy path and Copy relative path:** the same as in Files.
- **Keys and commands (ADR 0016):** `panel.changes` is bound to Ctrl+Shift+G by default.
- **Docs:** AGENTS.md, the configuration skill's `[keys]` defaults, and ADR 0021, already written.

## Testing Decisions

- A good test drives the app as a user does and asserts what the user sees: which files are listed, the lines and line numbers of a diff, the clipboard after a copy, the repository untouched afterwards. It doesn't inspect requests or git command lines.
- **`neno-server`'s bridge tests** against sandbox repositories built in each test:
  - **Comparisons:** `HEAD` → working tree with an untracked dotfile and an ignored file; staged changes; branch against branch with a merge base, and directly; a remote-tracking branch; a tag; a typed commit, valid and invalid.
  - **Kinds of change:** renames, mode changes, binary files, and a file over 1,000 lines.
  - **Scope and environment:** a subdirectory's scope and the whole repository; `git` off PATH.
  - **Read-only:** no `index.lock` is ever created, the index and refs are unchanged, and nothing contacts a remote.
- **Seam 2, `WindowUi` and golden images:**
  - **Views:** unified and side-by-side, wrapped and not, in two Themes.
  - **Pieces:** the file tree with counts, folded and expanded files, binary and renamed entries, and the fields with suggestions.
- **The app's headless window against the sandboxed Local Host:**
  - **Following the shell:** Changes follows `cd` into a repository and out of it, and refreshes after a command edits a file.
  - **Fields:** they reset in another repository.
  - **Copying:** Copy with reference from each column and from unified view, checked against the window's clipboard.
- **A container test** of Changes on a real Host with its own `git` (`…_on_almalinux_9`), on the images that gain `git` in `files-panel`.
- **The new messages** join the protocol fuzz target. The walkthrough gains a review step.
- **Prior art:** `neno-server`'s bridge tests, the app's palette and clipboard tests, and the golden images of dialogs and lists.

## Out of Scope

- Staging, committing, checking out, stashing, fetching or any other change to the repository.
- Word-level (intra-line) highlighting of changes.
- Comments, blame and history views.
- Submodules' own changes (listed as a changed submodule only).
- Comparing across repositories or Hosts.

## Further Notes

- **This spec needs `files-panel`:** the Panel, the menu, the highlighter and the copy actions arrive with it.
- **The comparison defaults follow GitHub:** branch against branch uses three dots, `A...B`.
