# Build Tape for distribution: one universal binary (Intel + Apple Silicon),
# ad-hoc signed, in dist/ with install notes.
#
#   make            build dist/tape and dist/INSTALL.txt
#   make install    copy it to $(PREFIX)/bin on this Mac
#   make clean      remove dist/
#
# Needs Xcode (or the command line tools) and both Rust targets:
#   rustup target add x86_64-apple-darwin aarch64-apple-darwin

BIN    := tape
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

.PHONY: all intel arm install clean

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

install: $(DIST)/$(BIN)
	install -d $(PREFIX)/bin
	install -m 755 $(DIST)/$(BIN) $(PREFIX)/bin/$(BIN)
	-@xattr -d com.apple.quarantine $(PREFIX)/bin/$(BIN) 2>/dev/null
	@echo "Installed $(PREFIX)/bin/$(BIN)"

clean:
	rm -rf $(DIST)
