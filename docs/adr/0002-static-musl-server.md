# neno-server is a fully static musl binary

The original plan built both binaries against dynamic glibc 2.34 (the AlmaLinux 9 baseline) and deferred musl. But remote hosts are where old distributions live. RHEL 8 ships glibc 2.28 and CentOS 7 ships 2.17, so a server linked against glibc 2.34 would not start on them. `neno-server` is therefore built fully static against musl, with a faster allocator than musl's default.

Static musl gives up NSS user lookups and system DNS, and the server needs neither: sshd already provides `HOME`, `USER` and `SHELL`, and the server never resolves hostnames. libghostty-vt lists `x86_64-linux-musl` as a Tier 1 target. The desktop Client stays on dynamic glibc 2.34, because it needs NSS for DNS.

Officially tested remote hosts: AlmaLinux/RHEL 8 and 9, Ubuntu 20.04 and later, Debian 11 and later. CentOS 7 is best-effort.
