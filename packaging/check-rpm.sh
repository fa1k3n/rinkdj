#!/bin/sh
# Check that a built RPM holds what it should: ovdj-engine the engine, OV DJ Web (without its dev/ tools) and the user
# service, and nothing of the desktop app; ovdj-desktop the app and the Stream Deck's udev rule; ovdj-kit the kit.
#   packaging/check-rpm.sh dist/ovdj-engine-0.1.0-4.fc45.x86_64.rpm
set -e
rpm=${1:?the RPM to check}
files=$(rpm -qlp "$rpm")
name=$(rpm -qp --qf '%{NAME}' "$rpm")
# the kit (#147) is a package of its own beside the engine
if [ "$name" = ovdj-kit ]; then
    for f in /usr/bin/ovdj-kit /usr/share/ovdj/kit/kit.json /usr/share/ovdj/kit/music/goals/red-light.flac /usr/lib/firewalld/zones/ovdj.xml /usr/lib/systemd/system/ovdj-kit.socket /usr/lib/systemd/system/ovdj-kit@.service; do
        echo "$files" | grep -qx "$f" || { echo "missing in $rpm: $f" >&2; exit 1; }
    done
    echo "$rpm: all there"
    exit
fi
if [ "$name" = ovdj-desktop ]; then
    for f in /usr/bin/ovdj-desktop /usr/lib/udev/rules.d/60-ovdj-streamdeck.rules /usr/lib/udev/rules.d/60-ovdj-shuttlepro.rules /usr/share/applications/ovdj-desktop.desktop /usr/share/icons/hicolor/scalable/apps/ovdj-desktop.svg; do
        echo "$files" | grep -qx "$f" || { echo "missing in $rpm: $f" >&2; exit 1; }
    done
    echo "$rpm: all there"
    exit
fi
[ "$name" = ovdj-engine ] || { echo "$rpm is not a package of OV DJ" >&2; exit 1; }
for f in /usr/bin/ovdj-engine /usr/libexec/ovdj/ovdj-engine-start \
         /usr/share/ovdj/ovcp-web/index.html /usr/share/ovdj/ovcp-web/app.webmanifest /usr/share/ovdj/ovcp-web/icons/touch-180.png /usr/share/ovdj/ovcp-web/fonts/OFL.txt \
         /usr/share/ovdj/ovcp-web/lang/web.sv.json /usr/share/ovdj/ovcp-web/lang/engine.sv.json \
         /usr/share/ovdj/default.toml /usr/share/ovdj/gametypes/standard.json /usr/share/ovdj/gametypes/normal-match.json \
         /usr/share/ovdj/gametypes/f10-poolspel.json /usr/share/ovdj/gametypes/wrestling.json /usr/share/ovdj/gametypes/handball.json /usr/share/ovdj/gametypes/basketball.json /usr/share/ovdj/ovcp-web/gametypes/index.json \
         /usr/lib/systemd/user/ovdj-engine.service /usr/lib/systemd/user/ovdj.service; do
    echo "$files" | grep -qx "$f" || { echo "missing in $rpm: $f" >&2; exit 1; }
done
if echo "$files" | grep -q '^/usr/share/ovdj/ovcp-web/dev'; then
    echo "the web screen's dev/ is in $rpm" >&2
    exit 1
fi
if echo "$files" | grep -q '^/usr/share/ovdj/kit'; then
    echo "the kit is in $rpm" >&2
    exit 1
fi
if { echo "$files" | grep -qE '^/usr/(share/applications|share/icons|lib/udev)/|^/usr/bin/ovdj-desktop' || rpm -qp --requires "$rpm" | grep -qi qt6; }; then
    echo "the desk is in $rpm" >&2
    exit 1
fi
echo "$rpm: all there"
