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
          # Bazel's test harness and Node launchers use these pinned utilities.
          # Compiler and SDK discovery still has no host programs on PATH.
          toolPath = pkgs.lib.makeBinPath [ pkgs.bash pkgs.coreutils pkgs.gnugrep pkgs.gnused pkgs.findutils ];
          nativeTestRunner = pkgs.writeShellScript "toanwood-native-test-runner" ''
            if ${pkgs.binutils-unwrapped}/bin/readelf -l "$1" 2>/dev/null \
              | ${pkgs.gnugrep}/bin/grep -q 'Requesting program interpreter:'; then
              exec ${pkgs.stdenv.cc.bintools.dynamicLinker} \
                --library-path ${nixpkgs.lib.makeLibraryPath (runtimeLibrariesFor pkgs)} "$@"
            fi
            exec "$@"
          '';
          bazelrc = pkgs.writeText "toanwood-nix.bazelrc" ''
            build --shell_executable=${pkgs.bash}/bin/bash
            build --action_env=PATH=${toolPath}
            build --host_action_env=PATH=${toolPath}
            test --test_env=PATH=${toolPath}
            ${nixpkgs.lib.optionalString pkgs.stdenv.hostPlatform.isLinux "test --run_under=${nativeTestRunner}"}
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
            packages = [ bazel ];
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
            packages = [ pkgs.cntb self.packages.${system}.porkbun pkgs.openssh pkgs.gh ];
          };
          default = developmentShell (if pkgs.stdenv.hostPlatform.isDarwin then pkgs.apple-sdk_15.sdkroot else null);
          release = developmentShell releaseSdk;
        });

      packages = forAllSystems (system:
        let
          pkgs = pkgsFor system;
          productionRecipe = pkgs.writeText "toanwood-production-recipe.nix" ''
            site:
            import ${./deploy/production.nix} {
              pkgs = import ${nixpkgs} { system = "${system}"; };
              ops = ${./deploy};
              inherit site;
            }
          '';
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
              export TOANWOOD_WORKING_DIRECTORY="$PWD"
              cd ${nixpkgs.lib.escapeShellArg self.outPath}
              exec bazel run --symlink_prefix=/ --lockfile_mode=error ${linker} //:toanwood -- "$@"
            '';
          };
          build = pkgs.writeShellApplication {
            name = "build-toanwood";
            runtimeInputs = [ pkgs.nix ];
            text = ''
              cd ${nixpkgs.lib.escapeShellArg self.outPath}
              exec nix develop --command bazel build //:toanwood "$@"
            '';
          };
        } // nixpkgs.lib.optionalAttrs (system == "x86_64-linux") {
          package-production = pkgs.writeShellApplication {
            name = "package-toanwood-production";
            runtimeInputs = [ pkgs.nix pkgs.coreutils ];
            text = ''
              if [[ $# != 2 ]]; then
                echo 'Usage: package-toanwood-production BAZEL_SITE OUTPUT_TARBALL' >&2
                exit 2
              fi
              TOANWOOD_BUNDLE_SITE=$(realpath -e -- "$1")
              export TOANWOOD_BUNDLE_SITE
              if [[ ! -d "$TOANWOOD_BUNDLE_SITE" ]]; then
                echo 'The Bazel site input must be a directory.' >&2
                exit 2
              fi
              bundle=$(nix build --impure --no-link --print-out-paths --expr '
                import ${productionRecipe} (builtins.path {
                  path = builtins.toPath (builtins.getEnv "TOANWOOD_BUNDLE_SITE");
                  name = "toanwood-bazel-site";
                })
              ')
              cp -- "$bundle/production.tar.gz" "$2"
            '';
          };
          deploy-production = pkgs.writeShellApplication {
            name = "deploy-toanwood-production";
            runtimeInputs = [
              self.packages.${system}.package-production
              pkgs.coreutils pkgs.git pkgs.gnutar pkgs.gzip pkgs.openssh
            ];
            text = builtins.readFile ./deploy/publish.sh;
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
      } // nixpkgs.lib.optionalAttrs (system == "x86_64-linux") {
        package-production = {
          type = "app";
          program = "${self.packages.${system}.package-production}/bin/package-toanwood-production";
        };
        deploy-production = {
          type = "app";
          program = "${self.packages.${system}.deploy-production}/bin/deploy-toanwood-production";
        };
      });
    };
}
