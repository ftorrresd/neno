# The server answers terminal queries, using facts the client sends

Programs query the terminal when they start: device attributes, cursor position, background colour, cell size in pixels. zmx, the closest prior art, lets the attached client answer these. neno instead has the Session's worker on the Host answer every query, from its own libghostty-vt terminal. Answers then arrive with no network round trip, and they still arrive while no Client is attached. Otherwise a program started in a detached Session could hang waiting for a reply.

The worker cannot see the user's Theme or font, so the Client in Control sends it its colours, cell pixel size and light/dark preference when it attaches and whenever they change, including when Control moves to another Client. While no Client is attached, the last values sent are used. The Client's own replica of the terminal never answers queries.

The light/dark preference is the active Theme's, never the desktop's. A Theme counts as light or dark by how bright its background is, unless its file states which it is. Themes don't follow the desktop's light or dark mode, so the desktop setting would be wrong whenever the two disagree: a dark Theme on a light desktop would lead vim to pick light colours. Two Clients attached to the same Session may use different Themes. Each draws the Session in its own Theme, and programs get the colours of the Client in Control.

Clipboard: programs in a Session may write to the local clipboard through OSC 52 (this can be turned off per Host). Clipboard reads are refused. libghostty-vt answers reads synchronously, so asking the user first is not possible.
