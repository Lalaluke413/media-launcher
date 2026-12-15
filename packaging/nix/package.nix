{
  lib,
  rustPlatform,
  pkg-config,
  makeWrapper,
  patchelf,
  udev,
  libglvnd,
  wayland,
  libxkbcommon,
  libxcb,
  libx11,
  libxcursor,
  libxi,
  libxrandr,
  mpv,
  mpv-unwrapped,
  yt-dlp,
  deno,
}:

let
  root = ../..;
  manifest = (lib.importTOML (root + "/Cargo.toml")).package;
  libmpv = lib.getLib mpv-unwrapped;
  runtimeLibraries = [
    libmpv
    libglvnd
    wayland
    libxkbcommon
    libxcb
    libx11
    libxcursor
    libxi
    libxrandr
  ];
  runtimeExecutables = [
    mpv
    yt-dlp
    deno
  ];
in
rustPlatform.buildRustPackage {
  pname = manifest.name;
  inherit (manifest) version;
  src = lib.fileset.toSource {
    inherit root;
    fileset = lib.fileset.unions [
      (root + "/Cargo.toml")
      (root + "/Cargo.lock")
      (root + "/build.rs")
      (root + "/src")
      (root + "/tests")
      (root + "/LICENSE")
      (root + "/packaging/config.toml")
      (root + "/packaging/media-launcher.desktop")
    ];
  };
  cargoLock.lockFile = root + "/Cargo.lock";

  strictDeps = true;
  nativeBuildInputs = [
    pkg-config
    makeWrapper
    patchelf
  ];
  buildInputs = [ udev ];

  postInstall = ''
    install -Dm644 packaging/media-launcher.desktop "$out/share/applications/media-launcher.desktop"
    install -Dm644 packaging/config.toml "$out/share/doc/media-launcher/config.example.toml"
    install -Dm644 LICENSE "$out/share/licenses/media-launcher/LICENSE"
  '';

  # Apply after automatic ELF path shrinking, which cannot see dlopen calls.
  postFixup = ''
    test -e "${libmpv}/lib/libmpv.so.2"
    patchelf --add-rpath "${lib.makeLibraryPath runtimeLibraries}" "$out/bin/media-launcher"
    wrapProgram "$out/bin/media-launcher" --suffix PATH : "${lib.makeBinPath runtimeExecutables}"
  '';

  doInstallCheck = true;
  installCheckPhase = ''
    runHook preInstallCheck
    env -u LD_LIBRARY_PATH PATH= "$out/bin/media-launcher" --help
    runHook postInstallCheck
  '';

  passthru = {
    inherit runtimeLibraries runtimeExecutables;
  };

  meta = {
    inherit (manifest) description;
    homepage = "https://github.com/Lalaluke413/media-launcher";
    license = lib.licenses.mit;
    mainProgram = "media-launcher";
    platforms = [ "x86_64-linux" ];
  };
}
