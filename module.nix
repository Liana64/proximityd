self: {
  config,
  lib,
  pkgs,
  ...
}: let
  cfg = config.services.proximityd;
  settingsFormat = pkgs.formats.toml {};
  configFile = settingsFormat.generate "proximityd-config.toml" cfg.settings;
in {
  options.services.proximityd = {
    enable = lib.mkEnableOption "Bluetooth proximity guard";

    package = lib.mkOption {
      type = lib.types.package;
      default = self.packages.${pkgs.stdenv.hostPlatform.system}.proximityd;
      description = "proximityd package to run";
    };

    settings = lib.mkOption {
      inherit (settingsFormat) type;
      description = "Contents of config.toml; see SPEC.md";
      example = {
        device = "AA:BB:CC:DD:EE:FF";
        actions = {
          weak = "lock";
          lost = "lock";
        };
      };
    };
  };

  config = lib.mkIf cfg.enable {
    environment.etc."xdg/proximityd/config.toml".source = configFile;

    systemd.user.services.proximityd = {
      description = "Bluetooth proximity guard";
      after = ["graphical-session.target"];
      partOf = ["graphical-session.target"];
      wantedBy = ["graphical-session.target"];
      restartTriggers = [configFile];
      serviceConfig = {
        ExecStart = lib.getExe cfg.package;
        ExecStopPost = "${pkgs.coreutils}/bin/rm -f %t/proximityd.json %t/proximityd.tmp";
        Restart = "on-failure";
        RestartSec = 5;
        CapabilityBoundingSet = "";
        NoNewPrivileges = true;
        ProtectSystem = "strict";
        ProtectHome = "read-only";
        PrivateTmp = true;
        ReadWritePaths = ["%t"];
        RestrictAddressFamilies = ["AF_UNIX" "AF_BLUETOOTH"];
        RestrictNamespaces = true;
        RestrictRealtime = true;
        LockPersonality = true;
        MemoryDenyWriteExecute = true;
        SystemCallArchitectures = "native";
        UMask = "0077";
      };
    };
  };
}
