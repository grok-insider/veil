{
  description = "Veil — freeze-first native screenshot and annotation tool in Rust + Rune.";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  nixConfig = {
    extra-substituters = [ "https://cache.fabrials.com/fabrials" ];
    extra-trusted-public-keys = [ "fabrials:vpcHFnI0zvmDmw7Hetdbew29BbS9JObpVNkzClA8Q3k=" ];
  };

  outputs = { self, nixpkgs }:
    let
      lib = nixpkgs.lib;
      systems = [ "x86_64-linux" "aarch64-linux" ];
      forAllSystems = lib.genAttrs systems;
    in
    {
      packages = forAllSystems (system: rec {
        veil = nixpkgs.legacyPackages.${system}.callPackage ./packaging/nix/package.nix { };
        default = veil;
      });

      homeManagerModules.default = import ./packaging/nix/home-manager.nix { inherit self; };

      checks = forAllSystems (system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
        in
        {
          default = self.packages.${system}.default;

          # The workflows and the scripts.
          lint = pkgs.runCommand "veil-lint" { nativeBuildInputs = [ pkgs.actionlint pkgs.shellcheck ]; } ''
            cd ${self}
            actionlint .github/workflows/*.yml
            find . -name '*.sh' -exec shellcheck {} +
            touch "$out"
          '';
        });

      devShells = forAllSystems (system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
          inherit (self.packages.${system}) veil;
        in
        {
          default = pkgs.mkShell {
            packages = [ pkgs.cargo pkgs.clippy pkgs.dbus pkgs.pulseaudio pkgs.rustc pkgs.rustfmt ] ++ veil.helpers;
            LD_LIBRARY_PATH = lib.makeLibraryPath veil.libraries;
            VEIL_REQUIRE_TOOLS = 1;
          };
        } // lib.optionalAttrs pkgs.stdenv.hostPlatform.isx86_64 {
          # For scripts/check-windows.sh.
          windows = pkgs.mkShell {
            packages = [
              pkgs.cargo-xwin
              pkgs.clang
              pkgs.lld
              pkgs.llvm
              pkgs.rustup
              pkgs.wine64Packages.stable
              pkgs.xvfb-run
            ];
            # What is on the path in Wine: the ffmpeg that CI has on Windows.
            WINEPATH = "Z:${
              pkgs.fetchzip {
                url = "https://github.com/GyanD/codexffmpeg/releases/download/9.1/ffmpeg-9.1-essentials_build.zip";
                hash = "sha256-d1Ch4s4u4syvbJO4l8vrxHCl1JsqlrncC8Qyu4B2K7g=";
              }
            }/bin";
          };
        });
    };
}
