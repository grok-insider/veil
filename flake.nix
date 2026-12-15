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
      runtimePath = pkgs: lib.makeBinPath [ pkgs.wl-clipboard pkgs.wf-recorder pkgs.ffmpeg pkgs.tesseract ];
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
              install -Dm644 packaging/linux/dev.fabrials.veil.desktop \
                "$out/share/applications/dev.fabrials.veil.desktop"
              install -Dm644 packaging/windows/msix/Assets/Square44x44Logo.targetsize-256.png \
                "$out/share/icons/hicolor/256x256/apps/dev.fabrials.veil.png"
              install -Dm644 packaging/windows/assets/veil-icon.svg \
                "$out/share/icons/hicolor/scalable/apps/dev.fabrials.veil.svg"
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
          tomlFormat = pkgs.formats.toml { };
          veilBin = "${cfg.package}/bin/veil";

          hyprlandDetected = config.wayland.windowManager.hyprland.enable or false;
          swayDetected = config.wayland.windowManager.sway.enable or false;

          # Convert universal combo like "Super+Shift+P" or "Print" to Hyprland "SUPER SHIFT, P"
          toHyprCombo = combo:
            let
              parts = lib.filter (s: s != "") (lib.splitString "+" combo);
              key = lib.last parts;
              rawMods = lib.init parts;
              mapMod = m:
                let l = lib.toLower m;
                in if l == "super" || l == "mod4" || l == "meta" then "SUPER"
                   else if l == "ctrl" || l == "control" then "CTRL"
                   else if l == "shift" then "SHIFT"
                   else if l == "alt" || l == "mod1" then "ALT"
                   else lib.toUpper m;
              mods = lib.concatStringsSep " " (map mapMod rawMods);
            in "${mods}, ${key}";

          # Convert universal combo like "Super+Shift+P" to Sway "Mod4+Shift+p"
          toSwayCombo = combo:
            let
              parts = lib.filter (s: s != "") (lib.splitString "+" combo);
              rawKey = lib.last parts;
              rawMods = lib.init parts;
              mapMod = m:
                let l = lib.toLower m;
                in if l == "super" || l == "meta" then "Mod4"
                   else if l == "ctrl" || l == "control" then "Control"
                   else if l == "shift" then "Shift"
                   else if l == "alt" then "Mod1"
                   else m;
              key = if lib.stringLength rawKey == 1 then lib.toLower rawKey else rawKey;
              mods = map mapMod rawMods;
            in lib.concatStringsSep "+" (mods ++ [ key ]);

          bindSpecs = lib.filter (b: b.combo != null && b.combo != "") [
            { combo = cfg.keybindings.capture; cmd = veilBin; }
            { combo = cfg.keybindings.screen; cmd = "${veilBin} capture --screen"; }
            { combo = cfg.keybindings.window; cmd = "${veilBin} capture --window"; }
            { combo = cfg.keybindings.pin; cmd = "${veilBin} pin --clipboard"; }
            { combo = cfg.keybindings.restorePins; cmd = "${veilBin} pin --restore"; }
          ];
        in
        {
          options.programs.veil = {
            enable = lib.mkEnableOption "Veil screenshot and annotation tool";

            package = lib.mkOption {
              type = lib.types.package;
              default = self.packages.${pkgs.stdenv.hostPlatform.system}.default;
              defaultText = lib.literalExpression "veil.packages.\${pkgs.stdenv.hostPlatform.system}.default";
              description = "Veil package to install.";
            };

            systemd.enable = lib.mkOption {
              type = lib.types.bool;
              default = true;
              description = "Run the resident veil daemon as a systemd user service.";
            };

            settings = lib.mkOption {
              type = tomlFormat.type;
              default = { };
              description = ''
                Optional declarative `~/.config/veil/config.toml` settings.
                Leave empty (`{ }`) to manage settings interactively from `veil settings`.
              '';
            };

            keybindings = {
              enable = lib.mkOption {
                type = lib.types.bool;
                default = true;
                description = "Install default Veil keybindings in enabled Wayland compositors (Hyprland / Sway).";
              };
              capture = lib.mkOption {
                type = lib.types.nullOr lib.types.str;
                default = "Print";
                description = "Shortcut for interactive region capture (set to null to disable).";
              };
              screen = lib.mkOption {
                type = lib.types.nullOr lib.types.str;
                default = "Shift+Print";
                description = "Shortcut for instant focused-monitor capture.";
              };
              window = lib.mkOption {
                type = lib.types.nullOr lib.types.str;
                default = "Ctrl+Print";
                description = "Shortcut for instant active window capture.";
              };
              pin = lib.mkOption {
                type = lib.types.nullOr lib.types.str;
                default = "Super+Shift+P";
                description = "Shortcut to pin the current clipboard image.";
              };
              restorePins = lib.mkOption {
                type = lib.types.nullOr lib.types.str;
                default = "Super+Shift+G";
                description = "Shortcut to restore click-through (ghost) pins.";
              };
            };

            hyprland = {
              enable = lib.mkOption {
                type = lib.types.bool;
                default = hyprlandDetected;
                defaultText = lib.literalExpression "config.wayland.windowManager.hyprland.enable";
                description = "Configure Hyprland integration (auto-enabled only when Home Manager manages Hyprland).";
              };
              noAnim = lib.mkOption {
                type = lib.types.bool;
                default = true;
                description = "Suppress Hyprland animations on Veil layer surfaces.";
              };
            };

            sway = {
              enable = lib.mkOption {
                type = lib.types.bool;
                default = swayDetected;
                defaultText = lib.literalExpression "config.wayland.windowManager.sway.enable";
                description = "Configure Sway keybindings (auto-enabled only when Home Manager manages Sway).";
              };
            };
          };

          config = lib.mkIf cfg.enable (lib.mkMerge [
            {
              home.packages = [ cfg.package ];

              xdg.configFile."veil/config.toml" = lib.mkIf (cfg.settings != { }) {
                source = tomlFormat.generate "veil-config.toml" cfg.settings;
              };

              systemd.user.services.veil = lib.mkIf cfg.systemd.enable {
                Unit = {
                  Description = "Veil resident screenshot daemon";
                  After = [ "graphical-session.target" ];
                  PartOf = [ "graphical-session.target" ];
                };

                Service = {
                  ExecStart = "${veilBin} daemon";
                  Restart = "on-failure";
                  RestartSec = 2;
                };

                Install.WantedBy = [ "graphical-session.target" ];
              };
            }

            (lib.mkIf cfg.hyprland.enable {
              wayland.windowManager.hyprland.settings = {
                layerrule = lib.mkIf cfg.hyprland.noAnim [
                  "no_anim on, match:namespace ^veil-(overlay|pin|toast|hud|frame)$"
                ];
                bind = lib.mkIf cfg.keybindings.enable (
                  map (b: "${toHyprCombo b.combo}, exec, ${b.cmd}") bindSpecs
                );
              };
            })

            (lib.mkIf (cfg.sway.enable && cfg.keybindings.enable) {
              wayland.windowManager.sway.config.keybindings = lib.listToAttrs (
                map (b: lib.nameValuePair (toSwayCombo b.combo) "exec ${b.cmd}") bindSpecs
              );
            })
          ]);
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
              pkgs.ffmpeg
              pkgs.tesseract
              pkgs.libxkbcommon
              pkgs.vulkan-loader
              pkgs.wayland
            ];
            LD_LIBRARY_PATH = lib.makeLibraryPath [ pkgs.libxkbcommon pkgs.vulkan-loader pkgs.wayland ];
          };
        });
    };
}
