{
  description = "rdper — a small native RDP client";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";

  outputs =
    { self, nixpkgs }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
        "aarch64-darwin"
      ];
      forAllSystems = nixpkgs.lib.genAttrs systems;
      pkgsFor = system: import nixpkgs { inherit system; };
      runtimeLibs =
        pkgs:
        with pkgs;
        lib.optionals stdenv.hostPlatform.isLinux [
          libGL
          libxkbcommon
          wayland
          libx11
          libxcursor
          libxi
          libxrandr
        ];
    in
    {
      packages = forAllSystems (
        system:
        let
          pkgs = pkgsFor system;
        in
        {
          default = pkgs.rustPlatform.buildRustPackage {
            pname = "rdper";
            version = "0.1.0";
            src = pkgs.lib.fileset.toSource {
              root = ./.;
              fileset = pkgs.lib.fileset.unions [
                ./Cargo.toml
                ./Cargo.lock
                ./src
                ./assets
                ./examples
                ./vendor
              ];
            };
            cargoLock.lockFile = ./Cargo.lock;
            nativeBuildInputs = [
              pkgs.pkg-config
              pkgs.cmake
            ]
            ++ pkgs.lib.optionals pkgs.stdenv.hostPlatform.isLinux [ pkgs.makeWrapper ];
            buildInputs = runtimeLibs pkgs;
            dontUseCmakeConfigure = true;
            # Build the locked AWS-LC source; nixpkgs' setup hook otherwise
            # requests a system library that is not one of our build inputs.
            AWS_LC_SYS_USE_SYSTEM = "0";
            # cargoSetupHook sets this after environment initialization.
            preBuild = ''
              export AWS_LC_SYS_USE_SYSTEM=0
            '';
            SSL_CERT_FILE = "${pkgs.cacert}/etc/ssl/certs/ca-bundle.crt";
            postInstall = ''
              install -Dm644 assets/icons/LICENSE.qlementine-icons $out/share/licenses/rdper/LICENSE.qlementine-icons
              install -Dm644 assets/fonts/Inter-LICENSE.txt $out/share/licenses/rdper/Inter-LICENSE.txt
              install -Dm644 vendor/iso7816/LICENSE-MIT $out/share/licenses/rdper/iso7816/LICENSE-MIT
              install -Dm644 vendor/iso7816/LICENSE-APACHE $out/share/licenses/rdper/iso7816/LICENSE-APACHE
            ''
            + pkgs.lib.optionalString pkgs.stdenv.hostPlatform.isLinux ''
              wrapProgram $out/bin/rdper \
                --prefix LD_LIBRARY_PATH : ${pkgs.lib.makeLibraryPath (runtimeLibs pkgs)}
              install -Dm644 assets/rdper.desktop $out/share/applications/rdper.desktop
              install -Dm644 assets/rdper.svg $out/share/icons/hicolor/scalable/apps/rdper.svg
            '';
            meta = {
              description = "A small, native remote desktop client";
              license = pkgs.lib.licenses.mit;
              mainProgram = "rdper";
              platforms = systems;
            };
          };
        }
      );

      apps = forAllSystems (system: {
        default = {
          type = "app";
          program = "${self.packages.${system}.default}/bin/rdper";
          meta.description = "Connect to a remote desktop";
        };
      });

      devShells = forAllSystems (
        system:
        let
          pkgs = pkgsFor system;
        in
        {
          default = pkgs.mkShell {
            packages = with pkgs; [
              cargo
              rustc
              rustfmt
              clippy
              cargo-deny
              pkg-config
              cmake
            ];
            buildInputs = runtimeLibs pkgs;
            LD_LIBRARY_PATH = pkgs.lib.makeLibraryPath (runtimeLibs pkgs);
            AWS_LC_SYS_USE_SYSTEM = "0";
            SSL_CERT_FILE = "${pkgs.cacert}/etc/ssl/certs/ca-bundle.crt";
          };
        }
      );

      checks = forAllSystems (system: {
        inherit (self.packages.${system}) default;
      });

      formatter = forAllSystems (system: (pkgsFor system).nixfmt-tree);
    };
}
