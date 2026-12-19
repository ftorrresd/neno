# 04: Prompts through askpass

**What to build:** Every question `ssh` asks (a password, a passphrase, a one-time code, a host-key confirmation) appears as a neno dialog through `SSH_ASKPASS`. A password Host asks once for all its Tabs and Transfers. Cancelling leaves the Host waiting for "Log in".

**Blocked by:** 02 (Tracer: a Host through one ssh run)

**Status:** ready-for-agent

- [ ] `neno` has a hidden askpass mode that relays each prompt over a private socket to the Connection that started `ssh`; `SSH_ASKPASS_REQUIRE=force` is set.
- [ ] The client core takes the helper's path and a prompt handler, so tests answer prompts in code.
- [ ] Confirmations (`SSH_ASKPASS_PROMPT=confirm`) show the question with yes and no; other prompts hide what is typed.
- [ ] Container tests: a password asked once for three Tabs and a Transfer; a one-time code; a host key accepted and refused; a prompt from a `ProxyCommand`'s own `ssh`.
- [ ] A cancelled prompt leaves the Connection needing a login, with no retry until the user asks.
