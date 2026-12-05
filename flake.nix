{
  description = "ToanWood guitar processor";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  # Unstable dropped Intel macOS; keep its last supported release pinned.
  inputs.nixpkgs-darwin-intel.url = "github:NixOS/nixpkgs/nixpkgs-26.05-darwin";

  outputs = { self, nixpkgs, nixpkgs-darwin-intel }:
    let
      systems = [ "x86_64-linux" "aarch64-linux" "x86_64-darwin" "aarch64-darwin" ];
      forAllSystems = nixpkgs.lib.genAttrs systems;
      pkgsFor = system: (if system == "x86_64-darwin" then nixpkgs-darwin-intel else nixpkgs).legacyPackages.${system};
      runtimeLibrariesFor = pkgs: nixpkgs.lib.optionals pkgs.stdenv.hostPlatform.isLinux [
        pkgs.alsa-lib pkgs.pipewire.jack
      ];
      bazelFor = pkgs:
        let
          # Bazel's test harness needs a shell and coreutils. Keep these pinned
          # by Nix rather than depending on the host distribution's /bin.
          bazelrc = pkgs.writeText "toanwood-nix.bazelrc" ''
            build --shell_executable=${pkgs.bash}/bin/bash
            test --test_env=PATH=${nixpkgs.lib.makeBinPath [ pkgs.bash pkgs.coreutils pkgs.gnugrep pkgs.gnused pkgs.findutils ]}
            ${nixpkgs.lib.optionalString pkgs.stdenv.hostPlatform.isLinux "test --test_env=LD_LIBRARY_PATH=${nixpkgs.lib.makeLibraryPath (runtimeLibrariesFor pkgs)}"}
            ${nixpkgs.lib.optionalString pkgs.stdenv.hostPlatform.isLinux "test --test_env=PIPEWIRE_LATENCY"}
          '';
        in pkgs.writeShellScriptBin "bazel" ''
          exec ${nixpkgs.lib.getExe pkgs.bazelisk} --bazelrc=${bazelrc} "$@"
        '';
    in {
      devShells = forAllSystems (system:
        let
          pkgs = pkgsFor system;
          # Use Nixpkgs' fixed-output SDK extraction on every release build host.
          appleSdkPackage = pkgs.path + "/pkgs/by-name/ap/apple-sdk";
          releaseSdk =
            (pkgs.callPackage (appleSdkPackage + "/common/fetch-sdk.nix") { })
              (builtins.fromJSON (builtins.readFile (appleSdkPackage + "/metadata/versions.json")))."15";
          runtimeLibraries = runtimeLibrariesFor pkgs;
          bazel = bazelFor pkgs;
          developmentShell = appleSdk: pkgs.mkShell ({
            packages = [ bazel pkgs.python3 ];
            shellHook = ''
              ${nixpkgs.lib.optionalString pkgs.stdenv.hostPlatform.isLinux ''
                # A per-client latency request, not a forced/global quantum.
                # Respect explicit user/server settings.
                export PIPEWIRE_LATENCY="''${PIPEWIRE_LATENCY:-128/48000}"
              ''}
            '';
          } // nixpkgs.lib.optionalAttrs pkgs.stdenv.hostPlatform.isLinux {
            LD_LIBRARY_PATH = nixpkgs.lib.makeLibraryPath runtimeLibraries;
          } // nixpkgs.lib.optionalAttrs (appleSdk != null) {
            TOANWOOD_APPLE_SDK = appleSdk;
          });
        in {
          deploy = pkgs.mkShell {
            packages = [ pkgs.cntb self.packages.${system}.porkbun pkgs.openssh ];
          };
          default = developmentShell (if pkgs.stdenv.hostPlatform.isDarwin then pkgs.apple-sdk_15.sdkroot else null);
          release = developmentShell releaseSdk;
        });

      packages = forAllSystems (system:
        let
          pkgs = pkgsFor system;
          linker = nixpkgs.lib.optionalString pkgs.stdenv.hostPlatform.isLinux
            "--run_under=${pkgs.stdenv.cc.bintools.dynamicLinker}";
        in {
          porkbun = pkgs.stdenvNoCC.mkDerivation (finalAttrs: {
            pname = "porkbun-cli";
            version = "0.3.0";
            src = pkgs.fetchurl {
              url = "https://registry.npmjs.org/@porkbunllc/cli/-/cli-${finalAttrs.version}.tgz";
              hash = "sha512-u9LfAhfgfkmTD5yWJXLN3UkaMV7A8QQADOm74wEhGdvVSCu2ZDGU7u1XtytphEFE2ghl+oqUf9Gz/pV8d4zWKw==";
            };
            nativeBuildInputs = [ pkgs.makeWrapper ];
            installPhase = ''
              runHook preInstall
              mkdir -p "$out/lib/porkbun"
              cp -r dist package.json "$out/lib/porkbun/"
              makeWrapper ${pkgs.lib.getExe pkgs.nodejs} "$out/bin/porkbun" \
                --add-flags "$out/lib/porkbun/dist/index.js"
              runHook postInstall
            '';
            meta.mainProgram = "porkbun";
          });
          default = pkgs.writeShellApplication {
            name = "toanwood";
            runtimeInputs = [ (bazelFor pkgs) ];
            text = ''
              ${nixpkgs.lib.optionalString pkgs.stdenv.hostPlatform.isLinux ''
                export LD_LIBRARY_PATH=${nixpkgs.lib.makeLibraryPath (runtimeLibrariesFor pkgs)}
                export PIPEWIRE_LATENCY="''${PIPEWIRE_LATENCY:-128/48000}"
              ''}
              ${nixpkgs.lib.optionalString pkgs.stdenv.hostPlatform.isDarwin ''
                export TOANWOOD_APPLE_SDK=${pkgs.apple-sdk_15.sdkroot}
              ''}
              cd ${nixpkgs.lib.escapeShellArg self.outPath}
              exec bazel run --symlink_prefix=/ --lockfile_mode=error ${linker} //:toanwood -- "$@"
            '';
          };
          build = pkgs.writeShellApplication {
            name = "build-toanwood";
            runtimeInputs = [ pkgs.nix ];
            text = ''
              exec nix develop --command bazel build //:toanwood "$@"
            '';
          };
        } // nixpkgs.lib.optionalAttrs pkgs.stdenv.hostPlatform.isLinux {
          linux-audio-runtime = pkgs.writeShellApplication {
            name = "toanwood-patch-audio-runtime";
            runtimeInputs = [ pkgs.patchelf ];
            text = ''
              exec patchelf --set-interpreter ${pkgs.stdenv.cc.bintools.dynamicLinker} \
                --add-rpath ${nixpkgs.lib.makeLibraryPath (runtimeLibrariesFor pkgs)} "$1"
            '';
          };
        });

      apps = forAllSystems (system: {
        default = {
          type = "app";
          program = "${self.packages.${system}.default}/bin/toanwood";
        };
        build = {
          type = "app";
          program = "${self.packages.${system}.build}/bin/build-toanwood";
        };
      });
    };
}
