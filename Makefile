# Build Tejp for distribution: one universal binary (Intel + Apple Silicon),
# ad-hoc signed, in dist/ with install notes.
#
#   make            build dist/tejp and dist/INSTALL.txt
#   make package    also pack dist/tejp-macos.tar.gz and dist/Tejp-app.tar.gz
#                   (+ .sha256) for download
#   make release    publish that as a GitHub release, tagged v<version> from
#                   Cargo.toml (needs gh, a clean tree and main pushed)
#   make install    copy it to $(PREFIX)/bin on this Mac (and remove the old
#                   `tape`, from before the app was renamed)
#   make app        build dist/Tejp.app, Tejp in a window of its own for old Macs
#                   without a good terminal, and dist/Tejp-app.tar.gz to copy
#                   there
#   make clean      remove dist/
#
# Needs Xcode (or the command line tools) and both Rust targets:
#   rustup target add x86_64-apple-darwin aarch64-apple-darwin

BIN    := tejp
# The name before Tejp (0.7): make install removes it.
OLD_BIN := tape
DIST   := dist
PREFIX ?= /usr/local
INTEL  := x86_64-apple-darwin
ARM    := aarch64-apple-darwin
SDK    := $(shell xcrun --show-sdk-version)

# The studio iMac runs OS X 10.10 Yosemite. rustc only goes down to 10.12 and
# marks the binary so; the one newer function it needs is provided by
# crates/tape-tui/src/compat.rs, so the mark is lowered after the build.
INTEL_MIN := 10.10
ARM_MIN   := 11.0

VERSION := $(shell sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
TAG     := v$(VERSION)
# Unversioned, so .../releases/latest/download/tejp-macos.tar.gz always works.
ARCHIVE := tejp-macos.tar.gz

APP       := $(DIST)/Tejp.app
# Unversioned too, for .../releases/latest/download/Tejp-app.tar.gz.
APP_ARCHIVE := Tejp-app.tar.gz
# Its own build folder, so the two kinds of tejp never mix.
APP_BUILD := target/window
APP_CARGO := cargo build --release --locked -p tape-tui --features window

.PHONY: all app app-intel app-arm intel arm package release install clean

all: $(DIST)/$(BIN) $(DIST)/INSTALL.txt
	@echo
	@lipo -info $(DIST)/$(BIN)
	@echo
	@cat $(DIST)/INSTALL.txt

intel:
	MACOSX_DEPLOYMENT_TARGET=$(INTEL_MIN) cargo build --release --locked --target $(INTEL) -p tape-tui

arm:
	MACOSX_DEPLOYMENT_TARGET=$(ARM_MIN) cargo build --release --locked --target $(ARM) -p tape-tui

$(DIST)/$(BIN): intel arm
	@mkdir -p $(DIST)
	@# Anything still imported from the system that 10.10 lacks would crash there.
	@if nm -u target/$(INTEL)/release/$(BIN) | grep -qx '_clock_gettime'; then \
		echo "error: the Intel build imports clock_gettime (missing on 10.10): is compat.rs linked?"; exit 1; fi
	vtool -set-version-min macos $(INTEL_MIN) $(SDK) -replace -output $(DIST)/$(BIN)-intel target/$(INTEL)/release/$(BIN)
	lipo -create -output $@ $(DIST)/$(BIN)-intel target/$(ARM)/release/$(BIN)
	@rm $(DIST)/$(BIN)-intel
	codesign --force --sign - $@

$(DIST)/INSTALL.txt: scripts/INSTALL.txt
	@mkdir -p $(DIST)
	cp $< $@

# One folder each, so the two can build at the same time (make app does).
app-intel:
	MACOSX_DEPLOYMENT_TARGET=$(INTEL_MIN) $(APP_CARGO) --target $(INTEL) --target-dir $(APP_BUILD)/intel

app-arm:
	MACOSX_DEPLOYMENT_TARGET=$(ARM_MIN) $(APP_CARGO) --target $(ARM) --target-dir $(APP_BUILD)/arm

app:
	$(MAKE) -j2 app-intel app-arm
	@if nm -u $(APP_BUILD)/intel/$(INTEL)/release/$(BIN) | grep -qx '_clock_gettime'; then \
		echo "error: the Intel build imports clock_gettime (missing on 10.10): is compat.rs linked?"; exit 1; fi
	rm -rf $(APP)
	mkdir -p $(APP)/Contents/MacOS $(APP)/Contents/Resources
	sed 's/VERSION/$(VERSION)/' assets/Info.plist > $(APP)/Contents/Info.plist
	cp assets/tejp.icns $(APP)/Contents/Resources/
	vtool -set-version-min macos $(INTEL_MIN) $(SDK) -replace -output $(APP_BUILD)/tejp-intel $(APP_BUILD)/intel/$(INTEL)/release/$(BIN)
	lipo -create -output $(APP)/Contents/MacOS/Tejp $(APP_BUILD)/tejp-intel $(APP_BUILD)/arm/$(ARM)/release/$(BIN)
	codesign --force --sign - $(APP)
	tar -czf $(DIST)/$(APP_ARCHIVE) -C $(DIST) Tejp.app
	@echo "Built $(APP) and $(DIST)/$(APP_ARCHIVE)"

package: $(DIST)/$(BIN) $(DIST)/INSTALL.txt app
	cp LICENSE $(DIST)/LICENSE
	tar -czf $(DIST)/$(ARCHIVE) -C $(DIST) $(BIN) INSTALL.txt LICENSE
	cd $(DIST) && shasum -a 256 $(ARCHIVE) > $(ARCHIVE).sha256
	cd $(DIST) && shasum -a 256 $(APP_ARCHIVE) > $(APP_ARCHIVE).sha256
	@cat $(DIST)/$(ARCHIVE).sha256 $(DIST)/$(APP_ARCHIVE).sha256

release:
	@test -z "$$(git status --porcelain)" || { echo "error: commit your changes first"; exit 1; }
	@git fetch -q origin
	@test "$$(git rev-parse HEAD)" = "$$(git rev-parse origin/main)" || { echo "error: push main first"; exit 1; }
	@! git ls-remote --exit-code --tags origin $(TAG) >/dev/null || { echo "error: $(TAG) exists: raise the version in Cargo.toml"; exit 1; }
	$(MAKE) package
	gh release create $(TAG) $(DIST)/$(ARCHIVE) $(DIST)/$(ARCHIVE).sha256 \
		$(DIST)/$(APP_ARCHIVE) $(DIST)/$(APP_ARCHIVE).sha256 \
		--target "$$(git rev-parse HEAD)" --title "Tejp $(TAG)" --notes-file scripts/release-notes.md
	git fetch -q --tags origin

install: $(DIST)/$(BIN)
	install -d $(PREFIX)/bin
	install -m 755 $(DIST)/$(BIN) $(PREFIX)/bin/$(BIN)
	-@xattr -d com.apple.quarantine $(PREFIX)/bin/$(BIN) 2>/dev/null
	@echo "Installed $(PREFIX)/bin/$(BIN)"
	@if [ -f $(PREFIX)/bin/$(OLD_BIN) ]; then rm -f $(PREFIX)/bin/$(OLD_BIN) && echo "Removed $(PREFIX)/bin/$(OLD_BIN) (now $(BIN))"; fi

clean:
	rm -rf $(DIST)
