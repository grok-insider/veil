# Veil with the programs it works with. Reading other languages takes
# `veil.override { ocrLanguages = [ "eng" "jpn" ]; }`, or `null` for the more than hundred there are.
{
  lib,
  rustPlatform,
  curl,
  desktop-file-utils,
  ffmpeg_8,
  fontconfig,
  libxkbcommon,
  tesseract,
  versionCheckHook,
  vulkan-loader,
  wayland,
  wf-recorder,
  wl-clipboard,
  xdg-utils,
  ocrLanguages ? [
    "deu"
    "eng"
    "fra"
    "ita"
    "por"
    "spa"
  ],
}:

let
  # Rune looks for these when it runs.
  libraries = [
    fontconfig
    libxkbcommon
    vulkan-loader
    wayland
  ];
  ocr = tesseract.override { enableLanguages = ocrLanguages; };
  helpers = [
    curl
    # The same as wf-recorder's, which is big enough to have only one.
    ffmpeg_8
    ocr
    wf-recorder
    wl-clipboard
    xdg-utils
  ];
in
rustPlatform.buildRustPackage {
  pname = "veil";
  inherit ((lib.importTOML ../../Cargo.toml).workspace.package) version;

  src = lib.fileset.toSource {
    root = ../..;
    fileset = lib.fileset.unions [
      ../../Cargo.lock
      ../../Cargo.toml
      # The tests hold these against the code.
      ../../README.md
      ../../config.example.toml
      ./home-manager.nix
      ../../crates
      ../linux
      ../windows/assets
      ../windows/msix/Assets
    ];
  };

  cargoLock = {
    lockFile = ../../Cargo.lock;
    # One crate of each repository is enough.
    outputHashes = {
      "fabrials-theme-0.1.0" = "sha256-vSJ869CXUArRlG/NxGwR8wITAYzVJ71gSV7T+L22YNk=";
      "rune-0.0.1" = "sha256-M7r18z5l6iMMYCd9QydGOaymFdHx8+LgVSsccjjP+JY=";
    };
  };

  env.VEIL_HELPERS = lib.makeBinPath helpers;

  nativeCheckInputs = helpers;
  preCheck = "export VEIL_REQUIRE_TOOLS=1";

  postInstall = ''
    install -Dm644 -t "$out/share/applications" packaging/linux/dev.fabrials.veil.desktop
    install -Dm644 -t "$out/share/systemd/user" packaging/linux/veil.service
    substituteInPlace "$out"/share/{applications/dev.fabrials.veil.desktop,systemd/user/veil.service} \
      --replace-fail /usr/bin/veil "$out/bin/veil"
    install -Dm644 packaging/windows/msix/Assets/Square44x44Logo.targetsize-256.png \
      "$out/share/icons/hicolor/256x256/apps/dev.fabrials.veil.png"
    install -Dm644 packaging/windows/assets/veil-icon.svg \
      "$out/share/icons/hicolor/scalable/apps/dev.fabrials.veil.svg"
    install -Dm644 -t "$out/share/doc/veil" config.example.toml
  '';

  stripAllList = [ "bin" ];
  postFixup = ''
    patchelf --add-rpath "${lib.makeLibraryPath libraries}" "$out/bin/veil"
  '';

  doInstallCheck = true;
  nativeInstallCheckInputs = [
    desktop-file-utils
    versionCheckHook
  ];
  # KWin gives its pictures to the program that a .desktop file names, so it has to be the one that
  # runs and not a wrapper around it.
  preInstallCheck = ''
    desktop-file-validate "$out/share/applications/dev.fabrials.veil.desktop"
    sed -n 's/^Exec=\([^ ]*\).*/\1/p' "$out/share/applications/dev.fabrials.veil.desktop" |
      while read -r program; do
        [ "$program" = "$out/bin/veil" ]
        isELF "$program"
      done
  '';

  passthru = { inherit helpers libraries; };

  meta = {
    description = "Screenshots that freeze the screen first, with annotation, recording and trimming";
    homepage = "https://github.com/grok-insider/veil";
    license = lib.licenses.mit;
    mainProgram = "veil";
    platforms = [
      "x86_64-linux"
      "aarch64-linux"
    ];
  };
}
