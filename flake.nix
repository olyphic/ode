# Modified for ode in 2026; derived from iamb. See NOTICE for attribution.
{
  description = "ode";
  nixConfig.bash-prompt = "[nix-develop]$ ";

  inputs = {
    nixpkgs.url = "github:nixos/nixpkgs/nixos-unstable";
    flake-utils.url = "github:numtide/flake-utils";
    crane.url = "github:ipetkov/crane";
    fenix = {
      url = "github:nix-community/fenix";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs = {
    self,
    nixpkgs,
    crane,
    flake-utils,
    fenix,
    ...
  }:
    flake-utils.lib.eachDefaultSystem (
      system: let
        pkgs = nixpkgs.legacyPackages.${system};
        inherit (pkgs) lib;

        # Fenix combines components with stdenvNoCC, whose Darwin PATH omits cctools.
        # Supply the tool used to patch Rust/clippy rpaths instead of ignoring failed patches.
        toolchainPkgs = pkgs.extend (_final: prev: {
          symlinkJoin = args: prev.symlinkJoin (args // {
            nativeBuildInputs = (args.nativeBuildInputs or [])
              ++ lib.optionals pkgs.stdenv.hostPlatform.isDarwin [ pkgs.darwin.cctools ];
          });
        });
        rust = import fenix {
          inherit system;
          pkgs = toolchainPkgs // {
            # Manifests are pinned evaluation data shared by every target. A native fetch
            # derivation here requires a foreign builder during `nix flake show/check`.
            fetchurl = args: builtins.fetchurl { inherit (args) url sha256; };
          };
        };

        rustToolchain = rust.fromToolchainFile {
          file = ./rust-toolchain.toml;
          # When the file changes, this hash must be updated.
          sha256 = "sha256-h+t2xTBz5yt2YIO+1VMIIGlCU7gyp2LYOFvaV1nwOXU=";
        };

        # Match CI's formatter exactly; fenix.latest follows the input lock's older nightly.
        rustNightly = rust.toolchainOf {
          channel = "nightly";
          date = "2026-11-20";
          sha256 = "sha256-axBIOyanKDHAdB/h6wkf3l1+DCa6/WAv4+vVKvZH684=";
        };
        rustFmtToolchain = rustNightly.withComponents [ "cargo" "rustc" "rust-std" "rustfmt" ];

        # These ZIP hashes match the Rust OpenTUI bootstrap's pinned archives.
        # fetchurl verifies the download; extraction is an ordinary offline derivation.
        opentuiPlatforms = {
          aarch64-darwin = { platform = "darwin-arm64"; hash = "sha256-L4zB3dSPF/GHhSNXSIHBYKUed5+VvCn7yB7AW6jOty0="; };
          x86_64-darwin = { platform = "darwin-x64"; hash = "sha256-fdCgLMT1rgYFLdiXZkMfXf+6M80juQdrVLi80pp3AlQ="; };
          aarch64-linux = { platform = "linux-arm64"; hash = "sha256-AdXLG9CVWE3iOimydZdh808GlItkSVkUXgFwdvlsvBs="; };
          x86_64-linux = { platform = "linux-x64"; hash = "sha256-1LOaQwci+U2fMekrI9SYxRTSfE4YotSNl7u90xn9jdc="; };
        };
        opentuiPlatform = opentuiPlatforms.${system};
        opentuiArchive = pkgs.fetchurl {
          url = "https://github.com/anomalyco/opentui/releases/download/v0.9.2/opentui-native-v0.9.2-${opentuiPlatform.platform}.zip";
          inherit (opentuiPlatform) hash;
        };
        opentuiNative = pkgs.runCommand "opentui-native-0.9.2-${opentuiPlatform.platform}" {
          nativeBuildInputs = [ pkgs.unzip ];
        } ''
          mkdir -p "$out"
          unzip -q ${opentuiArchive} -d "$out"
          test -f "$out/opentui.h"
          test -f "$out/libopentui.a"
        '';

        craneLib = (crane.mkLib pkgs).overrideToolchain rustToolchain;
        craneLibNightly = (crane.mkLib pkgs).overrideToolchain rustFmtToolchain;

        # rcodesign provides pure signing for Mach-O files and .app resources.
        # Its verifier is deliberately not used: the SDK helper calls Apple's
        # actual strict validator without requiring an impure /usr/bin tool.
        darwinCodesign = pkgs.stdenv.mkDerivation {
          pname = "ode-nix-codesign";
          version = "0.1.0";
          src = ./tools/nix-codesign;
          strictDeps = true;
          dontConfigure = true;
          buildPhase = ''
            runHook preBuild
            $CC -std=c11 -O2 -Wall -Wextra -Werror verify.c \
              -framework Security -framework CoreFoundation -o ode-verify-signature
            runHook postBuild
          '';
          installPhase = ''
            runHook preInstall
            mkdir -p "$out/bin"
            install -m755 ode-verify-signature "$out/bin/ode-verify-signature"
            substitute codesign.sh "$out/bin/codesign" \
              --subst-var-by shell ${pkgs.runtimeShell} \
              --subst-var-by env ${pkgs.coreutils}/bin/env \
              --subst-var-by runtime_path ${lib.makeBinPath [ pkgs.coreutils ]} \
              --subst-var-by rcodesign ${lib.getExe pkgs.rcodesign} \
              --subst-var-by verifier "$out/bin/ode-verify-signature"
            chmod 755 "$out/bin/codesign"
            ${pkgs.coreutils}/bin/env -i PATH=${lib.makeBinPath [ pkgs.coreutils ]} \
              HOME="$TMPDIR" TMPDIR="$TMPDIR" ${lib.getExe pkgs.rcodesign} \
              --config-file /dev/null sign --timestamp-url none -- "$out/bin/ode-verify-signature"
            runHook postInstall
          '';
          nativeInstallCheckInputs = [ pkgs.python3 ];
          doInstallCheck = true;
          installCheckPhase = ''
            runHook preInstallCheck
            python3 tests.py --adapter "$out/bin/codesign" --output "$out/fixture-results.json"
            runHook postInstallCheck
          '';
          # Do not mutate signatures after the strict validation fixtures pass.
          dontFixup = true;
        };

        src = lib.fileset.toSource {
          root = ./.;
          fileset = lib.fileset.unions [
            (craneLib.fileset.commonCargoSources ./.)
            # Cargo's source filter excludes non-Rust include_bytes!/include_str! assets.
            ./vendor
            # The audio helper/relink inventory and native notification builders
            # consume C, Objective-C, Python and README files as well as Rust.
            ./tools
            ./scripts/fixtures
            ./tests/terminal-harness/fixtures
            ./tests/terminal-harness/cases.json
            ./config.example.toml
            ./config.full.toml
            ./LICENSE
            ./NOTICE
            ./README.md

            ./docs/ode.1
            ./docs/ode.5
            ./docs/ode.svg
            ./docs/ode.metainfo.xml
            ./ode.desktop
          ];
        };

        # The standalone helper has its own lockfile. Vendor both closures so the
        # explicit setup command and the Cargo process it owns stay offline.
        cargoVendorDir = craneLib.vendorMultipleCargoDeps {
          cargoLockList = [ ./Cargo.lock ./tools/ode-audio/Cargo.lock ];
          cargoConfigs = [ ./.cargo/config.toml ];
        };
        audioSource = builtins.fromJSON (builtins.readFile ./tools/audio-native/ffmpeg.json);
        audioSourceArchive = pkgs.fetchurl {
          inherit (audioSource) url sha256;
        };
        audioRustTarget = pkgs.stdenv.hostPlatform.rust.rustcTarget;
        audioHelper = craneLib.mkCargoDerivation {
          pname = "ode-audio-helper";
          version = "0.1.0";
          inherit src cargoVendorDir;
          cargoArtifacts = null;
          doInstallCargoArtifacts = false;
          strictDeps = true;
          nativeBuildInputs = [ pkgs.pkg-config pkgs.cmake pkgs.gnumake pkgs.gnutar pkgs.xz ]
            ++ lib.optionals pkgs.stdenv.hostPlatform.isLinux [ pkgs.zig ]
            ++ lib.optionals pkgs.stdenv.hostPlatform.isDarwin [ darwinCodesign ];
          buildInputs = lib.optionals pkgs.stdenv.hostPlatform.isLinux [ pkgs.alsa-lib ];
          # Cargo/FFmpeg compilation has no network access. Only this fixed-output
          # input fetch and Crane's checksum-verified vendoring fetch sources.
          CARGO_NET_OFFLINE = "true";
          ODE_AUDIO_SOURCE_ARCHIVE = "${audioSourceArchive}";
          HOST_CC = "${pkgs.stdenv.cc}/bin/cc";
          CARGO_PROFILE_RELEASE_BUILD_OVERRIDE_STRIP = "none";
          RUSTFLAGS = lib.optionalString pkgs.stdenv.hostPlatform.isLinux
            "-C link-arg=-Wl,-rpath,${lib.makeLibraryPath [ pkgs.alsa-lib ]}";
          buildPhaseCargoCommand = ''
            export ZIG_GLOBAL_CACHE_DIR="$TMPDIR/ode-zig-global"
            export ZIG_LOCAL_CACHE_DIR="$TMPDIR/ode-zig-local"
            cargo run --offline --locked -p ode-opentui-setup -- --audio-helper
            cargo run --offline --locked -p ode-opentui-setup -- --audio-helper --verify
          '';
          doCheck = true;
          checkPhaseCargoCommand = ''
            export ODE_AUDIO_FFMPEG_DIR="$PWD/.opentui/audio-native/${audioRustTarget}"
            ${lib.optionalString pkgs.stdenv.hostPlatform.isDarwin "export MACOSX_DEPLOYMENT_TARGET=14.2"}
            cargo test --offline --locked --manifest-path tools/ode-audio/Cargo.toml --target ${audioRustTarget}
          '';
          installPhaseCommand = ''
            mkdir -p "$out"
            cp -R .opentui/audio-helper/${audioRustTarget}/. "$out/"
          '';
          # Signatures and all-file hashes were frozen by the setup command.
          # Stripping or rewriting a prepared binary would invalidate them.
          dontFixup = true;
        };

        commonArgs = rec {
          inherit src cargoVendorDir;
          strictDeps = true;
          cargoExtraArgs = "--locked --workspace";
          __darwinAllowLocalNetworking = pkgs.stdenv.hostPlatform.isDarwin;
          nativeBuildInputs = [ pkgs.pkg-config pkgs.cmake ]
            ++ lib.optionals pkgs.stdenv.hostPlatform.isDarwin [ darwinCodesign ];
          buildInputs = lib.optionals pkgs.stdenv.hostPlatform.isLinux [ pkgs.wayland pkgs.libxkbcommon ];
          nativeCheckInputs = [ pkgs.ffmpeg ];
          # Rust's self-contained lld can bypass Nix's ld-wrapper RUNPATH injection.
          # Pass this through Cargo to rustc so test binaries work before fixup as well.
          RUSTFLAGS = lib.optionalString pkgs.stdenv.hostPlatform.isLinux
            "-C link-arg=-Wl,-rpath,${lib.makeLibraryPath buildInputs}";
          OPENTUI_LIB_DIR = "${opentuiNative}";
          ODE_AUDIO_HELPER_DIR = "${audioHelper}";
          pname = "ode";
          version = self.shortRev or self.dirtyShortRev or "uncommitted";

          VERGEN_GIT_SHA = version;
        };

        # Build *just* the cargo dependencies, so we can reuse
        # all of that work (e.g. via cachix) when running in CI
        cargoArtifacts = craneLib.buildDepsOnly commonArgs;

        # Production HTTP clients initialize the native trust store even for localhost HTTP.
        # Supply normal CA roots only while running checks, without changing dependency builds.
        withLinuxCheckEnvironment = args: args // lib.optionalAttrs pkgs.stdenv.hostPlatform.isLinux {
          preCheck = ''
            if [[ -v SSL_CERT_FILE ]]; then
              odeCheckHadCaBundle=1
              odeCheckPreviousCaBundle="$SSL_CERT_FILE"
            else
              odeCheckHadCaBundle=0
            fi
            if [[ -v ODE_TEST_SHELL ]]; then
              odeCheckHadShell=1
              odeCheckPreviousShell="$ODE_TEST_SHELL"
            else
              odeCheckHadShell=0
            fi
            export SSL_CERT_FILE="${pkgs.cacert}/etc/ssl/certs/ca-bundle.crt"
            export ODE_TEST_SHELL="${pkgs.runtimeShell}"
          '' + "\n" + (args.preCheck or "");
          postCheck = (args.postCheck or "") + "\n" + ''
            if [[ "$odeCheckHadCaBundle" == 1 ]]; then
              export SSL_CERT_FILE="$odeCheckPreviousCaBundle"
            else
              unset SSL_CERT_FILE
            fi
            if [[ "$odeCheckHadShell" == 1 ]]; then
              export ODE_TEST_SHELL="$odeCheckPreviousShell"
            else
              unset ODE_TEST_SHELL
            fi
            unset odeCheckHadCaBundle odeCheckPreviousCaBundle odeCheckHadShell odeCheckPreviousShell
          '';
        };

        # Build the actual crate
        ode = craneLib.buildPackage (withLinuxCheckEnvironment (commonArgs // {
          inherit cargoArtifacts;
          # Workspace test drivers and fixture executables are development tools.
          cargoExtraArgs = "--locked --package ode --bin ode";
          # These hooks rewrite arbitrary bytes with sed. Once the signed audio
          # helper is embedded, changing its panic/source strings would invalidate
          # its inner signature and recorded hash. Keep normal outer fixup/signing;
          # the temporary closure cost can be reduced by compile-time path remaps.
          doNotRemoveReferencesToVendorDir = true;
          doNotRemoveReferencesToRustToolchain = true;

          nativeBuildInputs = commonArgs.nativeBuildInputs ++ [ pkgs.installShellFiles ];
          postInstall = ''
            mkdir -p completions
            ./target/release/ode --completions zsh > completions/_ode
            ./target/release/ode --completions bash > completions/ode.bash
            ./target/release/ode --completions fish > completions/ode.fish
            installShellCompletion --cmd ode completions/*

            installManPage $src/docs/ode.{1,5}
            install -D $src/docs/ode.svg -t $out/share/icons/hicolor/scalable/apps
            install -D $src/docs/ode.metainfo.xml $out/share/appdata/ode.appdata.xml
            install -D $src/ode.desktop -t $out/share/applications
          '';

          postFixup = lib.optionalString pkgs.stdenv.hostPlatform.isLinux ''
            # Verify the installed ELF itself works, without a shell runtime-library override.
            ${pkgs.binutils}/bin/readelf -d "$out/bin/ode" | grep -E 'NEEDED|RPATH|RUNPATH'
            env -u LD_LIBRARY_PATH -u LD_PRELOAD "$out/bin/ode" --version
          '';

          meta = {
            description = "Matrix client with clickable terminal widgets";
            mainProgram = "ode";
            license = lib.licenses.asl20;
          };
        }));
      in
      {
        checks = {
          opentui-native = opentuiNative;
          audio-helper = audioHelper;
          # Build the crate as part of `nix flake check`
          inherit ode;

          ode-clippy = craneLib.cargoClippy (commonArgs
            // {
              inherit cargoArtifacts;
              cargoClippyExtraArgs = "--all-targets -- --deny warnings";
            });

          ode-fmt = craneLibNightly.cargoFmt {
            inherit src;
            cargoExtraArgs = "--all";
          };

          ode-nextest = craneLib.cargoNextest (withLinuxCheckEnvironment (commonArgs
            // {
              inherit cargoArtifacts;
              partitions = 1;
              partitionType = "count";
              cargoNextestExtraArgs = "--no-fail-fast";
            }));
        } // lib.optionalAttrs pkgs.stdenv.hostPlatform.isDarwin {
          nix-codesign = darwinCodesign;
        };

        packages.default = ode;

        apps.default = flake-utils.lib.mkApp {
          drv = ode;
        };

        devShells.default = craneLib.devShell {
          # Inherit inputs from checks
          checks = self.checks.${system};

          OPENTUI_LIB_DIR = "${opentuiNative}";
          ODE_AUDIO_HELPER_DIR = "${audioHelper}";
          packages = with pkgs; [
            cargo-tarpaulin
            cargo-watch
            sqlite
          ];

          shellHook = ''
            # Prepend nightly rustfmt to PATH.
            export PATH="${rustNightly.rustfmt}/bin:$PATH"
          '';
        };
      }
    );
}
