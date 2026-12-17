# 08: Recipe failures show as Alerts

**Spec:** `.scratch/recipes/spec.md`

**What to build:** When a Recipe command fails, the user sees it the way they see any Alert: on the Tab, on the desktop, and in the new-tab menu if the Session is detached.

**Blocked by:** 01 (The worker runs a Tab's commands at the prompt), neno-mvp 36 (Alerts)

**Status:** ready-for-agent

- [ ] A Recipe-failure Alert marks a background Tab and raises a desktop notification naming the command and its exit status.
- [ ] A detached Session with a Recipe-failure Alert is marked in the new-tab menu.
- [ ] The Tab being looked at gets no extra Alert, as with other Alerts.
- [ ] Tested at the GUI seam with a failing command in a background Tab and in a detached Session.
