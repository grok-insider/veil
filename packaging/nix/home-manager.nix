# Veil in Home Manager: the program, its service, its settings, and its shortcuts in the compositors
# that Home Manager configures.
{ self }:
{
  config,
  lib,
  options,
  pkgs,
  ...
}:

let
  cfg = config.programs.veil;
  tomlFormat = pkgs.formats.toml { };
  veil = "${cfg.package}/bin/veil";

  managers = config.wayland.windowManager;
  # Hyprland reads Lua since 0.55, and Home Manager writes that unless it is told not to.
  isLua = (managers.hyprland.configType or "hyprlang") == "lua";

  shortcuts = lib.filter ({ keys, ... }: keys != null && keys != "") [
    {
      keys = cfg.keybindings.capture;
      arguments = [ ];
    }
    {
      keys = cfg.keybindings.screen;
      arguments = [ "capture" "--screen" ];
    }
    {
      keys = cfg.keybindings.window;
      arguments = [ "capture" "--window" ];
    }
    {
      keys = cfg.keybindings.pin;
      arguments = [ "pin" "--clipboard" ];
    }
    {
      keys = cfg.keybindings.restorePins;
      arguments = [ "pin" "--restore" ];
    }
  ];

  # niri does not say where its windows are.
  shortcutsForNiri = lib.filter ({ arguments, ... }: arguments != [ "capture" "--window" ]) shortcuts;

  # `write` with the modifiers and the key of each shortcut, and with what it runs.
  each =
    write:
    map (
      { keys, arguments }:
      let
        # A plus sign can be the key as well.
        plain = lib.replaceStrings [ "++" "+ +" ] [ "+Plus" "+Plus" ] keys;
        parts = map lib.trim (lib.splitString "+" plain);
      in
      write (map modifier (lib.init parts)) (key (lib.last parts)) ([ veil ] ++ arguments)
    );

  wrong = what: throw "programs.veil.keybindings: ${what}";

  modifier =
    name:
    {
      alt = "Alt";
      control = "Ctrl";
      ctrl = "Ctrl";
      meta = "Super";
      mod1 = "Alt";
      mod4 = "Super";
      shift = "Shift";
      super = "Super";
      win = "Super";
      windows = "Super";
    }
    .${lib.toLower name} or (wrong "“${name}” is not Super, Ctrl, Alt or Shift");

  # The name in xkb of the key that `veil settings` calls `name`.
  key =
    name:
    let
      simple = lib.toLower (lib.replaceStrings [ " " "_" "-" ] [ "" "" "" ] name);
      digit = builtins.match "(numpad|kp)([0-9])" simple;
    in
    if builtins.match "[a-zA-Z0-9]" name != null || builtins.match "f([1-9]|1[0-9]|2[0-4])" simple != null then
      lib.toUpper simple
    else if digit != null then
      lib.elemAt keypad (lib.toInt (lib.last digit))
    # Those that `veil settings` has no name for go by the one they have in xkb.
    else if builtins.match "XF86[a-zA-Z0-9]+|U[0-9A-F]{4,6}|0x[0-9a-f]{2,8}|${letters}" name != null then
      name
    else
      keyNames.${name} or keyNames.${simple} or (wrong (
        if builtins.match "[ -~]*" name == null then
          "the key that types “${name}” goes by its name in xkb, as in “ecaron”, which wev tells"
        else
          "there is no key called “${name}”"
      ));

  # The names in xkb of those that are not in English.
  letters = lib.concatStringsSep "|" [
    "[a-z](acute|abovedot|breve|caron|cedilla|circumflex|diaeresis|doubleacute|grave|macron|ogonek|ring|slash|stroke|tilde)"
    "ae|eng|eth|idotless|kra|oe|ssharp|thorn"
    "(Arabic|Cyrillic|Greek|Thai|Ukrainian|hebrew)_[a-zA-Z_]+"
  ];

  # The digits of the numeric keypad without Num Lock, which compositors take no notice of.
  keypad = [
    "KP_Insert"
    "KP_End"
    "KP_Down"
    "KP_Next"
    "KP_Left"
    "KP_Begin"
    "KP_Right"
    "KP_Home"
    "KP_Up"
    "KP_Prior"
  ];

  # A test of veil-core compares them with those of `veil settings`.
  keyNames = {
    "'" = "apostrophe";
    "," = "comma";
    "-" = "minus";
    "." = "period";
    "/" = "slash";
    ";" = "semicolon";
    "=" = "equal";
    "[" = "bracketleft";
    "\\" = "backslash";
    "]" = "bracketright";
    "`" = "grave";
    "apostrophe" = "apostrophe";
    "backslash" = "backslash";
    "backspace" = "BackSpace";
    "bracketleft" = "bracketleft";
    "bracketright" = "bracketright";
    "break" = "Pause";
    "comma" = "comma";
    "del" = "Delete";
    "delete" = "Delete";
    "down" = "Down";
    "end" = "End";
    "enter" = "Return";
    "equal" = "equal";
    "esc" = "Escape";
    "escape" = "Escape";
    "grave" = "grave";
    "home" = "Home";
    "ins" = "Insert";
    "insert" = "Insert";
    "left" = "Left";
    "menu" = "Menu";
    "minus" = "minus";
    "pagedown" = "Page_Down";
    "pageup" = "Page_Up";
    "pause" = "Pause";
    "period" = "period";
    "pgdn" = "Page_Down";
    "pgdown" = "Page_Down";
    "pgup" = "Page_Up";
    "plus" = "plus";
    "print" = "Print";
    "printscreen" = "Print";
    "prtsc" = "Print";
    "prtscn" = "Print";
    "prtscr" = "Print";
    "return" = "Return";
    "right" = "Right";
    "scrolllock" = "Scroll_Lock";
    "semicolon" = "semicolon";
    "slash" = "slash";
    "space" = "space";
    "tab" = "Tab";
    "up" = "Up";
  };

  forSway = {
    Alt = "Mod1";
    Ctrl = "Control";
    Shift = "Shift";
    Super = "Mod4";
  };

  layers = "^veil-(overlay|pin|toast|hud|frame)$";
in
{
  options.programs.veil = {
    enable = lib.mkEnableOption "Veil, a screenshot and annotation tool";

    package = lib.mkOption {
      type = lib.types.package;
      default = self.packages.${pkgs.stdenv.hostPlatform.system}.default;
      defaultText = lib.literalExpression "veil.packages.\${pkgs.stdenv.hostPlatform.system}.default";
      description = "The Veil to install.";
    };

    systemd.enable = lib.mkOption {
      type = lib.types.bool;
      default = true;
      description = "Whether Veil stays resident, as a service of the user, so that captures open at once.";
    };

    settings = lib.mkOption {
      type = tomlFormat.type;
      default = { };
      example = lib.literalExpression ''
        {
          general.format = "webp";
          capture.on_release = "copy";
        }
      '';
      description = ''
        What to write to {file}`~/.config/veil/config.toml`. See
        <https://github.com/grok-insider/veil/blob/master/config.example.toml>.
        While this is empty, `veil settings` can change the file.
      '';
    };

    keybindings =
      let
        shortcut =
          default: what:
          lib.mkOption {
            type = lib.types.nullOr lib.types.str;
            inherit default;
            description = "Shortcut that ${what}. `null` for none.";
          };
      in
      {
        enable = lib.mkOption {
          type = lib.types.bool;
          default = true;
          description = "Whether to give Veil its shortcuts in Hyprland, Sway and niri.";
        };
        capture = shortcut "Print" "captures a region";
        screen = shortcut "Shift+Print" "captures the screen in use";
        window = shortcut "Ctrl+Print" "captures the active window (not in niri, which does not say where it is)";
        pin = shortcut "Super+Shift+P" "pins the image in the clipboard";
        restorePins = shortcut "Super+Shift+G" "lets the pointer reach the click-through pins again";
      };

    hyprland = {
      enable = lib.mkOption {
        type = lib.types.bool;
        default = managers.hyprland.enable or false;
        defaultText = lib.literalExpression "config.wayland.windowManager.hyprland.enable";
        description = "Whether to add Veil to the configuration of Hyprland that Home Manager writes.";
      };
      noAnim = lib.mkOption {
        type = lib.types.bool;
        default = true;
        description = "Whether what Veil shows appears without the animations of Hyprland.";
      };
    };

    sway.enable = lib.mkOption {
      type = lib.types.bool;
      default = managers.sway.enable or false;
      defaultText = lib.literalExpression "config.wayland.windowManager.sway.enable";
      description = "Whether to add Veil to the configuration of Sway that Home Manager writes.";
    };

    niri.enable = lib.mkOption {
      type = lib.types.bool;
      default = managers.niri.enable or false;
      defaultText = lib.literalExpression "config.wayland.windowManager.niri.enable";
      description = "Whether to add Veil to the configuration of niri that Home Manager writes.";
    };
  };

  config = lib.mkIf cfg.enable (
    lib.mkMerge [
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
            ExecStart = "${veil} daemon";
            Restart = "on-failure";
            RestartSec = 2;
            # Another Veil is already running.
            RestartPreventExitStatus = 75;
            # Only Veil is told to stop. It ends its recorders itself, so that their files are whole,
            # and what was copied stays on the clipboard.
            KillMode = "process";
            TimeoutStopSec = 45;
            # It does little, and somebody is waiting for it. What works in the background does not
            # go first.
            CPUWeight = 500;
          };

          Install.WantedBy = [ "graphical-session.target" ];
        };
      }

      # Lines of its own: a value in `settings` or `keybindings` could take the place of those that
      # are there already.
      (lib.mkIf cfg.hyprland.enable {
        wayland.windowManager.hyprland.extraConfig =
          let
            rule =
              if isLua then
                ''
                  hl.layer_rule({
                    name = "veil",
                    match = { namespace = "${layers}" },
                    no_anim = true,
                  })
                ''
              else
                "layerrule = no_anim on, match:namespace ${layers}\n";
            bind =
              modifiers: key: command:
              let
                names = map lib.toUpper modifiers;
                run = lib.concatStringsSep " " command;
              in
              if isLua then
                ''
                  hl.bind("${lib.concatStringsSep " + " (names ++ [ key ])}", hl.dsp.exec_cmd("${run}"))
                ''
              else
                "bind = ${lib.concatStringsSep " " names}, ${key}, exec, ${run}\n";
          in
          lib.optionalString cfg.hyprland.noAnim rule
          + lib.optionalString cfg.keybindings.enable (lib.concatStrings (each bind shortcuts));
      })

      (lib.mkIf (cfg.sway.enable && cfg.keybindings.enable) {
        wayland.windowManager.sway.extraConfig =
          let
            bind =
              modifiers: key: command:
              let
                # Sway goes by what the key types.
                typed = if lib.stringLength key == 1 then lib.toLower key else key;
                names = map (name: forSway.${name}) modifiers ++ [ typed ];
              in
              # It warns at every start of a key that was taken, as Print is by default, and goes by
              # what a key types in the alphabet that is in use, unless it is told to find it first.
              "bindsym --to-code --no-repeat --no-warn ${lib.concatStringsSep "+" names} exec ${lib.concatStringsSep " " command}\n";
          in
          lib.concatStrings (each bind shortcuts);
      })

      # Not every Home Manager knows niri.
      (lib.optionalAttrs (options.wayland.windowManager ? niri) (
        lib.mkIf (cfg.niri.enable && cfg.keybindings.enable) {
          wayland.windowManager.niri.extraConfig =
            let
              # To niri `Mod+P` is another key than `Super+P`. Of those that fit what is pressed the first
              # counts, and its owner's come before these, which only replace those of the same name.
              modIsSuper = (managers.niri.settings.input.mod-key or "Super") == "Super";
              withMod = if modIsSuper then lib.replaceStrings [ "Super" ] [ "Mod" ] else lib.id;
              bind =
                modifiers: key: command:
                let
                  keys = lib.concatStringsSep "+" (modifiers ++ [ key ]);
                in
                lib.genAttrs [ keys (withMod keys) ] (_: {
                  _props.repeat = false;
                  spawn = command;
                });
              binds = lib.mergeAttrsList (each bind shortcutsForNiri);
              file = pkgs.writeText "veil.kdl" (lib.hm.generators.toKDL { } { inherit binds; });
            in
            # niri takes no second `binds` in a file. Of those in several, the last to have a key counts.
            lib.mkAfter ''include "${file}"'';
        }
      ))
    ]
  );
}
