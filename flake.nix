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
      runtimePath = pkgs: lib.makeBinPath [ pkgs.wl-clipboard pkgs.wf-recorder pkgs.ffmpeg ];
    in
    {
      packages = forAllSystems (system:
        let
          pkgs = import nixpkgs { inherit system; };
          windowLibs = [ pkgs.libxkbcommon pkgs.vulkan-loader pkgs.wayland ];
          veil = pkgs.rustPlatform.buildRustPackage {
            pname = "veil";
            version = (lib.importTOML ./Cargo.toml).workspace.package.version;
            src = lib.cleanSourceWith {
              src = lib.cleanSource ./.;
              filter = path: _type:
                let base = baseNameOf path;
                in base != "target" && base != "result" && base != "docs" && base != ".github";
            };
            cargoLock =
              let
                runeHash = "sha256-atUXPY9sLwdeoTm0yrl80LrIT+gQfSJ36eeX3P5yAmc=";
              in
              {
                lockFile = ./Cargo.lock;
                outputHashes = {
                  "fabrials-theme-0.1.0" = "sha256-vSJ869CXUArRlG/NxGwR8wITAYzVJ71gSV7T+L22YNk=";
                  "naga-30.0.1" = runeHash;
                  "parley_engine-0.12.0" = runeHash;
                  "rune-0.0.1" = runeHash;
                  "rune-core-0.0.1" = runeHash;
                  "rune-edit-0.0.1" = runeHash;
                  "rune-gpu-0.0.1" = runeHash;
                  "rune-image-0.0.1" = runeHash;
                  "rune-media-0.0.1" = runeHash;
                  "rune-motion-0.1.0" = runeHash;
                  "rune-spell-0.0.1" = runeHash;
                  "rune-staging-0.0.1" = runeHash;
                  "rune-taffy-0.0.1" = runeHash;
                  "rune-text-0.0.1" = runeHash;
                  "rune-tiny-skia-path-0.11.4" = runeHash;
                  "sctk-adwaita-0.10.1" = runeHash;
                  "wgpu-hal-30.0.1" = runeHash;
                  "winit-0.30.13" = runeHash;
                };
              };
            nativeBuildInputs = [ pkgs.pkg-config pkgs.makeBinaryWrapper ];
            buildInputs = windowLibs;
            doCheck = true;
            postInstall = ''
              wrapProgram "$out/bin/veil" \
                --suffix PATH : "${runtimePath pkgs}" \
                --prefix LD_LIBRARY_PATH : "${lib.makeLibraryPath windowLibs}"
            '';
            postFixup = ''
              strip --strip-all "$out/bin/.veil-wrapped"
            '';
            meta = {
              description = "Freeze-first native screenshot and annotation tool in Rust + Rune";
              homepage = "https://github.com/grok-insider/veil";
              license = lib.licenses.mit;
              mainProgram = "veil";
              platforms = systems;
            };
          };
        in
        {
          inherit veil;
          default = veil;
        });

      apps = forAllSystems (system: {
        default = {
          type = "app";
          program = "${self.packages.${system}.default}/bin/veil";
        };
      });

      homeManagerModules.default = { config, lib, pkgs, ... }:
        let
          cfg = config.programs.veil;
        in
        {
          options.programs.veil = {
            enable = lib.mkEnableOption "Veil screenshot tool";

            package = lib.mkOption {
              type = lib.types.package;
              default = self.packages.${pkgs.stdenv.hostPlatform.system}.default;
              defaultText = lib.literalExpression "veil.packages.\${pkgs.stdenv.hostPlatform.system}.default";
              description = "Veil package to install.";
            };

            systemd.enable = lib.mkOption {
              type = lib.types.bool;
              default = true;
              description = "Whether to run the resident veil daemon as a systemd user service.";
            };

            hyprland.noAnim = lib.mkOption {
              type = lib.types.bool;
              default = true;
              description = "Suppress Hyprland animations on the veil-overlay layer surface.";
            };
          };

          config = lib.mkIf cfg.enable {
            home.packages = [ cfg.package ];

            systemd.user.services.veil = lib.mkIf cfg.systemd.enable {
              Unit = {
                Description = "Veil resident screenshot daemon";
                After = [ "graphical-session.target" ];
                PartOf = [ "graphical-session.target" ];
              };

              Service = {
                ExecStart = "${cfg.package}/bin/veil daemon";
                Restart = "on-failure";
                RestartSec = 2;
              };

              Install.WantedBy = [ "graphical-session.target" ];
            };

            wayland.windowManager.hyprland.settings.layerrule = lib.mkIf cfg.hyprland.noAnim [
              "no_anim on, match:namespace ^veil-(overlay|pin|toast|hud|frame)$"
            ];
          };
        };

      checks = forAllSystems (system: {
        default = self.packages.${system}.default;
      });

      devShells = forAllSystems (system:
        let
          pkgs = import nixpkgs { inherit system; };
        in
        {
          default = pkgs.mkShell {
            packages = [
              pkgs.rustc
              pkgs.cargo
              pkgs.clippy
              pkgs.rustfmt
              pkgs.pkg-config
              pkgs.wl-clipboard
              pkgs.libxkbcommon
              pkgs.vulkan-loader
              pkgs.wayland
            ];
            LD_LIBRARY_PATH = lib.makeLibraryPath [ pkgs.libxkbcommon pkgs.vulkan-loader pkgs.wayland ];
          };
        });
    };
}
