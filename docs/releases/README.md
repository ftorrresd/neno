# Release checklist results

One file per Release, `<release-id>.md`, with the results of the manual
checklist in `../release-checklist.md` on GNOME Wayland, GNOME X11 and KDE.
Start one with `cargo xtask checklist new <release-id>`, fill it in while
going through the checklist, and commit it with the release.
`cargo xtask checklist check` (also run by `cargo test -p xtask`) fails
while any file here has an item without a result.
