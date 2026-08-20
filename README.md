# proximityd

Bluetooth proximity guard, kind of like buskill but with a daemon. Lock/suspend
or power off when a device exits the proximity.

## Setup

Pair and then trust a device to the host.

```sh
proximityd [config.toml]
```

Config is checked in `$XDG_CONFIG_HOME/proximityd/config.toml` and `/etc/xdg/proximityd/config.toml`.

**Example config**
```toml
device = "AA:BB:CC:DD:EE:FF"
rssi_low = -75
rssi_high = -65

[actions]
weak = "lock"
lost = "lock"
warn = ["notify-send", "proximityd", "signal weak"]
```

## waybar

The daemon keeps a waybar status line in `$XDG_RUNTIME_DIR/proximityd.json`

Style by state — the CSS class is one of disarmed/near/weak/lost/fired/error:

```css
#custom-proximityd.weak { color: @warning; }
#custom-proximityd.lost { color: @error; }
```

## NixOS

```nix
{
  inputs.proximityd.url = "github:.../proximityd";

  imports = [proximityd.nixosModules.default];

  services.proximityd = {
    enable = true;
    settings = {
      device = "AA:BB:CC:DD:EE:FF";
      actions = {
        weak = "lock";
        lost = "lock";
      };
    };
  };
}
```
