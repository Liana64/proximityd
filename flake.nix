{
  description = "Bluetooth proximity guard: weak or lost link runs a configured action";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs = {
    self,
    nixpkgs,
  }: let
    systems = ["x86_64-linux" "aarch64-linux"];
    eachSystem = f:
      nixpkgs.lib.genAttrs systems (
        system: f nixpkgs.legacyPackages.${system}
      );
  in {
    checks = nixpkgs.lib.genAttrs systems (system: {
      build = self.packages.${system}.proximityd;
    });

    packages = eachSystem (pkgs: rec {
      default = proximityd;
      proximityd = pkgs.rustPlatform.buildRustPackage {
        pname = "proximityd";
        version = "0.1.0";
        src = self;
        cargoLock.lockFile = ./Cargo.lock;
        nativeBuildInputs = [pkgs.pkg-config];
        buildInputs = [pkgs.dbus];
        meta.mainProgram = "proximityd";
      };
    });

    devShells = eachSystem (pkgs: {
      default = pkgs.mkShell {
        packages = with pkgs; [
          cargo
          rustc
          clippy
          rustfmt
          rust-analyzer
          pkg-config
          dbus
        ];
      };
    });

    nixosModules.default = import ./module.nix self;
  };
}
