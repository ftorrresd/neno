#!/bin/sh
# Turns a base image with OpenSSH installed into a neno test Host. Runs as
# root at image build time, on every distribution, so it sticks to POSIX sh
# and tools every image has.
set -eu

# The unprivileged test account. Its password equals its name.
useradd --create-home --shell /bin/bash neno-test
echo 'neno-test:neno-test' | chpasswd

ssh-keygen -A

# Without CAP_AUDIT_WRITE, pam_loginuid fails and sshd refuses every login.
if [ -f /etc/pam.d/sshd ]; then
    sed -i 's/^session[[:space:]]*required[[:space:]]*pam_loginuid\.so/session optional pam_loginuid.so/' /etc/pam.d/sshd
fi

# systemd leaves these behind in some images; they block non-root logins.
rm -f /run/nologin /var/run/nologin

install -m 0755 /tmp/neno-host/start /usr/local/sbin/neno-host-start

# The zsh frameworks the Containerfile fetched: /opt/neno-zsh/<name>, for
# every account to read and none to write (oh-my-zsh refuses group-writable
# directories). They must match their pinned hashes first.
if [ -d /tmp/neno-host/zsh ]; then
    (cd /tmp/neno-host/zsh && sha256sum -c /tmp/neno-host/zsh.sha256)
fi
for archive in /tmp/neno-host/zsh/*.tar.gz; do
    [ -e "$archive" ] || continue
    name=$(basename "$archive" .tar.gz)
    mkdir -p "/opt/neno-zsh/$name"
    tar -xzf "$archive" -C "/opt/neno-zsh/$name" --strip-components=1 --no-same-owner
    chmod -R go-w,a+rX "/opt/neno-zsh/$name"
done
