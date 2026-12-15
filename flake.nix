{
  description = "Media Launcher, a controller-operated mpv frontend";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs =
    { nixpkgs, ... }:
    let
      system = "x86_64-linux";
      pkgs = nixpkgs.legacyPackages.${system};
      launcher = pkgs.callPackage ./packaging/nix/package.nix { };
    in
    {
      packages.${system} = {
        default = launcher;
        media-launcher = launcher;
      };

      apps.${system}.default = {
        type = "app";
        program = pkgs.lib.getExe launcher;
        meta.description = launcher.meta.description;
      };

      devShells.${system}.default = pkgs.mkShell {
        inputsFrom = [ launcher ];
        packages = [
          pkgs.rustfmt
          pkgs.clippy
        ] ++ launcher.runtimeExecutables;
        shellHook = ''
          export LD_LIBRARY_PATH="''${LD_LIBRARY_PATH:+$LD_LIBRARY_PATH:}${pkgs.lib.makeLibraryPath launcher.runtimeLibraries}"
        '';
      };

      checks.${system}.media-launcher = launcher;
    };
}
