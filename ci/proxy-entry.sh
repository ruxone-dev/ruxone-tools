#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-or-later
# Entry point of the containers on a machine that reaches the internet only
# through a proxy with its own certificate, such as a cloud session: points the
# distribution's package manager at both, and at servers that are the
# distribution's own. Then runs the command.
set -e
: "${https_proxy:?}" "${SSL_CERT_FILE:?}"
as_root() { if [ "$(id -u)" = 0 ]; then "$@"; else sudo "$@"; fi; }
. /etc/os-release
case $ID in
    ubuntu | debian)
        find /etc/apt -name '*.list' -o -name '*.sources' | while read -r f; do
            as_root sed -i 's#http://#https://#' "$f"
        done
        printf 'Acquire::https::CaInfo "%s";\nAcquire::https::Proxy "%s";\n' "$SSL_CERT_FILE" "$https_proxy" |
            as_root tee /etc/apt/apt.conf.d/99proxy >/dev/null ;;
    fedora)
        printf 'proxy=%s\nsslcacert=%s\n' "$https_proxy" "$SSL_CERT_FILE" >>/etc/dnf/dnf.conf
        find /etc/yum.repos.d /usr/share/dnf5/repos.d -name '*.repo' 2>/dev/null | while read -r f; do
            sed -i -e 's/^metalink=/#&/' \
                -e 's,^#baseurl=http://download.example/pub/fedora/linux,baseurl=https://dl.fedoraproject.org/pub/fedora/linux,' "$f"
        done
        # On a server of its own; no job needs it.
        find /etc/yum.repos.d /usr/share/dnf5/repos.d -name '*openh264*' -exec sed -i 's/^enabled=1/enabled=0/' {} + 2>/dev/null ;;
    opensuse*)
        # The other names send zypper on to mirrors of other people.
        # Tumbleweed only: Leap writes its .repo files anew.
        sed -i -E 's#https?://(download|cdn).opensuse.org#https://downloadcontentcdn.opensuse.org#' /etc/zypp/repos.d/*.repo
        # On a server of its own; without it zypper ends with an error.
        rm -f /etc/zypp/repos.d/*openh264*.repo
        cp "$SSL_CERT_FILE" /etc/pki/trust/anchors/proxy.crt
        update-ca-certificates ;;
    arch)
        cp "$SSL_CERT_FILE" /etc/ca-certificates/trust-source/anchors/proxy.crt
        trust extract-compat
        # Its own server for every region, not a content network.
        sed -i '/geo.mirror.pkgbuild.com/!d' /etc/pacman.d/mirrorlist ;;
esac
exec "$@"
