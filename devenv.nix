{ pkgs, ... }:

{
  languages.rust = {
    enable = true;
    components = [
      "rustc"
      "cargo"
      "clippy"
      "rustfmt"
      "rust-analyzer"
    ];
  };

  packages = with pkgs; [
    cmake
    git
    pkg-config
  ];

  treefmt = {
    enable = true;
    config = {
      projectRootFile = "Cargo.toml";
      settings.global.excludes = [
        "Cargo.lock"
        "devenv.lock"
        "target/**"
      ];
      programs = {
        rustfmt.enable = true;
        nixfmt.enable = true;
      };
    };
  };

  git-hooks.hooks = {
    treefmt.enable = true;
    clippy = {
      enable = true;
      settings.allFeatures = true;
    };
    end-of-file-fixer = {
      enable = true;
      excludes = [
        "^Cargo\\.lock$"
        "^devenv\\.lock$"
      ];
    };
    trim-trailing-whitespace = {
      enable = true;
      excludes = [
        "^Cargo\\.lock$"
        "^devenv\\.lock$"
      ];
    };
  };

  enterTest = ''
    cargo fmt --check
    cargo clippy --all-targets -- -D warnings
    cargo test
  '';
}
