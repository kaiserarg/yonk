{
  description = "Yonk: agent-native semantic merge engine (merges code function by function)";

  inputs = {
    # The channel tarball, not github:NixOS/nixpkgs: it is lockable (immutable
    # redirect), matches the official flake registry and needs no GitHub API
    # call, so `nix flake update` works without a token or rate limit.
    nixpkgs.url = "https://channels.nixos.org/nixos-unstable/nixexprs.tar.xz";
  };

  outputs =
    { self, nixpkgs }:
    let
      lib = nixpkgs.lib;
      systems = [
        "x86_64-linux"
        "aarch64-linux"
        "x86_64-darwin"
        "aarch64-darwin"
      ];
      forAllSystems = f: lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});

      # The version comes from Cargo.toml (the crate uses `version.workspace`),
      # never a hard-coded string, so a release bump needs no flake edit.
      # crates/yonk/tests/packaging_nix.rs checks this.
      cargoToml = builtins.fromTOML (builtins.readFile ./Cargo.toml);
      version = cargoToml.workspace.package.version;

      # Only what cargo needs, so docs or swarm edits don't rebuild the package.
      src = lib.fileset.toSource {
        root = ./.;
        fileset = lib.fileset.unions [
          ./Cargo.toml
          ./Cargo.lock
          ./crates
        ];
      };

      mkYonk =
        pkgs:
        pkgs.rustPlatform.buildRustPackage {
          pname = "yonk";
          inherit version src;
          cargoLock.lockFile = ./Cargo.lock;
          cargoBuildFlags = [
            "--package"
            "yonk"
          ];
          # The test suite shells out to git, jj and sh fixtures outside the
          # filtered source; CI (.github/workflows/ci.yml) runs it instead.
          doCheck = false;
          meta = {
            description = "Agent-native semantic merge: merges code function by function so parallel AI agents stop hitting false conflicts";
            homepage = "https://github.com/kaiserarg/yonk";
            license = lib.licenses.asl20;
            mainProgram = "yonk";
          };
        };
    in
    {
      packages = forAllSystems (pkgs: rec {
        yonk = mkYonk pkgs;
        default = yonk;
      });

      apps = forAllSystems (pkgs: rec {
        yonk = {
          type = "app";
          program = "${self.packages.${pkgs.stdenv.hostPlatform.system}.yonk}/bin/yonk";
          meta.description = "Run the yonk CLI";
        };
        default = yonk;
      });

      devShells = forAllSystems (pkgs: {
        default = pkgs.mkShell {
          inputsFrom = [ self.packages.${pkgs.stdenv.hostPlatform.system}.yonk ];
          packages = with pkgs; [
            cargo
            rustc
            rustfmt
            clippy
            rust-analyzer
            git
          ];
        };
      });

      formatter = forAllSystems (pkgs: pkgs.nixfmt);
    };
}
