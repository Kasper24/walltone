{
  description = "Walltone";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    flake-utils.url = "github:numtide/flake-utils";
  };

  outputs =
    {
      self,
      nixpkgs,
      flake-utils,
    }:
    flake-utils.lib.eachDefaultSystem (
      system:
      let
        pkgs = nixpkgs.legacyPackages.${system};
        walltone = pkgs.callPackage ./packaging/nix/package.nix { };
      in
      {
        packages = {
          default = walltone;
          walltone = walltone;
        };

        devShells.default = pkgs.mkShell {
          packages =
            with pkgs;
            [
              cargo
              clippy
              rustc
              rustfmt
              rust-analyzer
              pkg-config
              clang
              llvmPackages.libclang
              ffmpeg
              wayland
            ]
            ++ lib.optionals stdenv.hostPlatform.isLinux [
              alsa-lib
              # Shows the scenes and web pages.
              linux-wallpaperengine
            ];

          LIBCLANG_PATH = "${pkgs.llvmPackages.libclang.lib}/lib";

          # Opened at run time, so nothing records where they are.
          LD_LIBRARY_PATH = pkgs.lib.optionalString pkgs.stdenv.hostPlatform.isLinux (
            pkgs.lib.makeLibraryPath (
              with pkgs;
              [
                libGL
                libxkbcommon
                vulkan-loader
                wayland
                libx11
                libxcursor
                libxi
                libxrandr
                libxcb
              ]
            )
          );
        };
      }
    );
}
