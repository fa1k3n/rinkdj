# OV DJ: the engine with its web screen, and the desktop app (which drives the Stream Deck), as two packages.
# On aarch64 (a Raspberry Pi, #146) only the engine is built, and the kit (#147).
# Build: packaging/build-rpm.sh (in a container of the Fedora release to build for).
%ifarch aarch64
%bcond desk 0
%else
%bcond desk 1
%endif
%global debug_package %{nil}
# the engine with what a real install needs: the network edges, sound, the media folder, following OVR and Spotify
%global engine_features server,sound,media,ovr,spotify,mcp

Name:           ovdj
Version:        0.1.0
Release:        %{?nightly:0.%{nightly}}%{!?nightly:4}%{?dist}
Summary:        On Venue DJ: music for hockey games
# the program GPL-3.0-only; the Antonio font OFL-1.1 (reserved name), OV DJ Web's Barlow font OFL-1.1
License:        GPL-3.0-only AND OFL-1.1-RFN AND OFL-1.1
URL:            https://github.com/fa1k3n/ovdj
Source0:        %{name}-%{version}.tar.gz

BuildRequires:  cargo
BuildRequires:  rust
BuildRequires:  gcc-c++
BuildRequires:  cmake
BuildRequires:  alsa-lib-devel
BuildRequires:  pkgconfig
%if %{with desk}
BuildRequires:  ninja-build
# the Stream Deck, driven by the desktop app: hidapi (hidraw)
BuildRequires:  hidapi-devel
BuildRequires:  qt6-qtbase-devel
BuildRequires:  qt6-qtdeclarative-devel
# lrelease: the texts in Swedish (#259)
BuildRequires:  qt6-qttools-devel
BuildRequires:  desktop-file-utils
%else
# the kit's sample songs are made in the build (packaging/kit/samples.py)
BuildRequires:  python3-numpy
BuildRequires:  flac
%endif
BuildRequires:  systemd-rpm-macros

%description
OV DJ (On Venue DJ) plays the music at hockey games: goal songs for the home
and away teams, break music, sound effects and start and end points for every
song. OV DJ Engine plays, and OV DJ Desktop and OV DJ Web are its screens.

%package -n ovdj-engine
Summary:        On Venue DJ: the engine that plays the music, and its web screen
License:        GPL-3.0-only AND OFL-1.1
# The names before #254: ovdj, the box alone on aarch64, and puckspin, with the desktop app in it. An update from puckspin
# gets both new packages, as both take its place. Before #136 it was called rinkdj.
Obsoletes:      ovdj < 0.1.0-4
Provides:       ovdj = %{version}-%{release}
%if %{with desk}
Obsoletes:      puckspin < 0.1.0-4
Obsoletes:      rinkdj < 0.2
%endif
# libopus, built in from the source in the crate opusic-sys
Provides:       bundled(opus) = 1.6
# from stretch/signalsmith (MIT)
Provides:       bundled(signalsmith-stretch) = 1.3.1
# Lua (MIT), built in from the source in the crate lua-src (#335)
Provides:       bundled(lua) = 5.4.9
# Every sound goes through PipeWire's PulseAudio server; a small install (Fedora Server, Minimal) has none.
Recommends:     pipewire-pulseaudio
Recommends:     wireplumber
# the start script asks it for the user's music folder, which has another name in another language
Recommends:     xdg-user-dirs
%if %{with desk}
# Spotify plays through its web player in Firefox, tapped into the mix with pactl and parec. Recommends, not Requires:
# without them only local files play. Not on ARM: Firefox has no Widevine there.
Recommends:     firefox
Recommends:     pulseaudio-utils
%endif

%description -n ovdj-engine
OV DJ Engine is the box at the venue: it plays the music into the venue's
sound system, knows the game and serves every screen over OVCP. This package
holds it (ovdj-engine) with OV DJ Web, the screen for a browser, as the user
service ovdj-engine (not enabled by default). OV DJ Desktop may run on
another computer.

%if %{with desk}
%package -n ovdj-desktop
Summary:        On Venue DJ: the desktop app the music operator uses
License:        GPL-3.0-only AND OFL-1.1-RFN AND OFL-1.1
Obsoletes:      puckspin < 0.1.0-4
Provides:       puckspin = %{version}-%{release}
Obsoletes:      rinkdj < 0.2
Provides:       bundled(opus) = 1.6
Requires:       hidapi
# on this computer, or on another one
Recommends:     ovdj-engine
# the Stream Deck's Solarized keys are drawn in Noto Sans
Recommends:     google-noto-sans-vf-fonts

%description -n ovdj-desktop
OV DJ Desktop is the app the music operator uses at a hockey game: the
shortcuts, the set list, the songs and the game sheet. It also drives a
Stream Deck. The music is played by OV DJ Engine, on this computer or on
another one.
%else
%package -n ovdj-kit
Summary:        Makes a Raspberry Pi a portable OV DJ kit
License:        GPL-3.0-only
BuildArch:      noarch
Requires:       ovdj-engine = %{version}-%{release}
# its own Wi-Fi with addresses for the phones, and the name ovdj.local
Requires:       NetworkManager-wifi
Requires:       dnsmasq
Requires:       avahi
Requires:       iw
Requires:       pipewire-pulseaudio
Requires:       wireplumber

%description -n ovdj-kit
A portable OV DJ to lend to others: a Raspberry Pi that starts OV DJ by itself,
with its own Wi-Fi and a game with sample songs. Installing this changes
nothing yet: "sudo ovdj-kit setup" makes the computer a kit.
%endif

%prep
%autosetup
# two README.md would land on the same path in the doc folder
cp clients/qt/README.md README-desktop.md
cp ovcp/README.md README-ovcp.md
cp clients/ovcp-web/fonts/OFL.txt OFL-Barlow.txt
cp stretch/signalsmith/LICENSE.txt LICENSE-signalsmith-stretch.txt
cp packaging/lua-LICENSE.txt LICENSE-lua.txt
cp stretch/signalsmith/signalsmith-linear/LICENSE.txt LICENSE-signalsmith-linear.txt

%build
cargo build --release --locked -p ovdj-engine --features %{engine_features}
%if %{with desk}
%cmake -S clients/qt -G Ninja -DBUILD_TESTING=ON
%cmake_build
%else
packaging/kit/samples.py kit
%endif

%check
cargo test --release --locked --workspace
cargo test --release --locked -p ovdj-engine --features %{engine_features}
%if %{with desk}
cd %{__cmake_builddir}
QT_QPA_PLATFORM=offscreen ctest -L unit --output-on-failure
%else
packaging/kit/test.sh target/release/ovdj-engine kit
%endif

%install
install -Dm755 target/release/ovdj-engine %{buildroot}%{_bindir}/ovdj-engine
# OV DJ Web, without its development tools (dev/: the fake server and the tests)
mkdir -p %{buildroot}%{_datadir}/ovdj/ovcp-web
cp -a clients/ovcp-web/. %{buildroot}%{_datadir}/ovdj/ovcp-web/
rm -rf %{buildroot}%{_datadir}/ovdj/ovcp-web/dev
install -Dm644 ovcp/default.example.toml %{buildroot}%{_datadir}/ovdj/default.toml
# the game types (#49): the standard one and the examples, for every screen (the web screen has them in gametypes/ too)
mkdir -p %{buildroot}%{_datadir}/ovdj/gametypes
install -m644 clients/ovcp-web/gametypes/*.json %{buildroot}%{_datadir}/ovdj/gametypes/
install -Dm755 packaging/ovdj-engine-start %{buildroot}%{_libexecdir}/ovdj/ovdj-engine-start
sed -i 's|/usr/share/ovdj/|%{_datadir}/ovdj/|' %{buildroot}%{_libexecdir}/ovdj/ovdj-engine-start
install -Dm644 packaging/ovdj-engine.service %{buildroot}%{_userunitdir}/ovdj-engine.service
sed -i 's|^ExecStart=.*|ExecStart=%{_libexecdir}/ovdj/ovdj-engine-start|' %{buildroot}%{_userunitdir}/ovdj-engine.service
# its name before #254: where it is enabled as that, it goes on starting by itself
ln -s ovdj-engine.service %{buildroot}%{_userunitdir}/ovdj.service
%if %{with desk}
%cmake_install
install -Dm644 packaging/ovdj-desktop.desktop %{buildroot}%{_datadir}/applications/ovdj-desktop.desktop
install -Dm644 assets/ovdj.svg %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/ovdj-desktop.svg
install -Dm644 assets/ovdj-256.png %{buildroot}%{_datadir}/icons/hicolor/256x256/apps/ovdj-desktop.png
install -Dm644 assets/ovdj-64.png %{buildroot}%{_datadir}/icons/hicolor/64x64/apps/ovdj-desktop.png
install -Dm644 packaging/60-ovdj-streamdeck.rules %{buildroot}%{_udevrulesdir}/60-ovdj-streamdeck.rules
install -Dm644 packaging/60-ovdj-shuttlepro.rules %{buildroot}%{_udevrulesdir}/60-ovdj-shuttlepro.rules
desktop-file-validate %{buildroot}%{_datadir}/applications/ovdj-desktop.desktop
%else
mkdir -p %{buildroot}%{_datadir}/ovdj/kit
cp -r kit/. %{buildroot}%{_datadir}/ovdj/kit/
install -Dm755 packaging/kit/ovdj-kit %{buildroot}%{_bindir}/ovdj-kit
install -Dm644 packaging/kit/ovdj.xml %{buildroot}%{_prefix}/lib/firewalld/zones/ovdj.xml
install -Dm644 -t %{buildroot}%{_unitdir} packaging/kit/ovdj-kit.socket packaging/kit/ovdj-kit@.service
%endif

%if %{with desk}
%files -n ovdj-desktop
%license LICENSE OFL-Barlow.txt clients/qt/fonts/OFL.txt
%doc README-desktop.md
%{_bindir}/ovdj-desktop
%{_datadir}/applications/ovdj-desktop.desktop
%{_datadir}/icons/hicolor/*/apps/ovdj-desktop.*
%{_udevrulesdir}/60-ovdj-streamdeck.rules
%{_udevrulesdir}/60-ovdj-shuttlepro.rules
%else
%files -n ovdj-kit
%license LICENSE
%doc packaging/kit/GUIDE.md
%{_bindir}/ovdj-kit
%{_unitdir}/ovdj-kit.socket
%{_unitdir}/ovdj-kit@.service
%{_datadir}/ovdj/kit/
%{_prefix}/lib/firewalld/zones/ovdj.xml

%endif

%files -n ovdj-engine
%if %{without desk}
%exclude %{_datadir}/ovdj/kit
%endif
%license LICENSE OFL-Barlow.txt LICENSE-signalsmith-stretch.txt LICENSE-signalsmith-linear.txt LICENSE-lua.txt
%doc README.md README-ovcp.md
%{_bindir}/ovdj-engine
%{_libexecdir}/ovdj/
%{_datadir}/ovdj/
%{_userunitdir}/ovdj-engine.service
%{_userunitdir}/ovdj.service

%changelog
* Wed Dec 23 2026 OV DJ <noreply@users.noreply.github.com> - 0.1.0-4
- One name (#254): puckspin is now OV DJ Desktop (ovdj-desktop) and the server OV DJ Engine (ovdj-engine), a package each.
  The service is ovdj-engine; its old name, ovdj, still works

* Tue Dec 22 2026 Puckspin <noreply@users.noreply.github.com> - 0.1.0-3
- On aarch64 the box alone, as the package ovdj (#146), and the portable kit, ovdj-kit (#147)

* Tue Dec 22 2026 Puckspin <noreply@users.noreply.github.com> - 0.1.0-2
- RinkDJ is now Puckspin (the desk, puckspin) and OV DJ (the server, ovdj) (#136)

* Mon Dec 21 2026 Puckspin <noreply@users.noreply.github.com> - 0.1.0-1
- The Stream Deck is driven by puckspin itself (#81): no rinkdj-deck any more

* Mon Dec 21 2026 Puckspin <noreply@users.noreply.github.com> - 0.1.0-1
- The old engine (rinkdj-engine), its service and the old web client are gone: ovdj serves every screen

* Sun Dec 20 2026 Puckspin <noreply@users.noreply.github.com> - 0.1.0-1
- The OVCP server ovdj, its web screen and the user service ovdj (not enabled)
- Game types in /usr/share/ovdj/gametypes: standard, a normal match, F10 poolspel, professional wrestling, handball, basketball

* Sat Dec 19 2026 Puckspin <noreply@users.noreply.github.com> - 0.1.0-1
- First package: engine, desktop client, web client
