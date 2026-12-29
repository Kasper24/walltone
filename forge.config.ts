import fs from "node:fs";
import path from "node:path";
import type { ForgeConfig } from "@electron-forge/shared-types";
import { MakerDeb } from "@electron-forge/maker-deb";
import { MakerRpm } from "@electron-forge/maker-rpm";
import { MakerZIP } from "@electron-forge/maker-zip";
import { VitePlugin } from "@electron-forge/plugin-vite";
import { FusesPlugin } from "@electron-forge/plugin-fuses";
import { FuseV1Options, FuseVersion } from "@electron/fuses";

// The wallpaper daemon, which goes with the app if it has been built. Packages
// for distributions install it by themselves.
const runtime = path.resolve(
  "target/release",
  process.platform === "win32" ? "walltone-runtime.exe" : "walltone-runtime"
);

const config: ForgeConfig = {
  packagerConfig: {
    executableName: "walltone",
    ignore: [/^\/(target|walltone-(app|protocol|runtime))($|\/)/],
    extraResource: fs.existsSync(runtime) ? [runtime] : [],
    asar: {
      unpack: "**/node_modules/{sharp,@img,keytar,conf}/**/*",
    },
    icon: "assets/icon",
    electronZipDir: process.env.ELECTRON_FORGE_ELECTRON_ZIP_DIR,
  },
  makers: [
    new MakerDeb({
      options: {
        name: "walltone",
        version: "0.0.1",
        productName: "Walltone",
        description: "Wallpaper and theme management application",
        homepage: "https://github.com/kasper24/walltone",
        icon: "assets/icon.png",
        categories: ["Utility"],
        depends: ["libsecret-1-0", "ffmpeg", "libasound2 | libasound2t64"],
      },
    }),
    new MakerRpm({
      options: {
        name: "walltone",
        version: "0.0.1",
        productName: "Walltone",
        description: "Wallpaper and theme management application",
        license: "GPL-3.0",
        group: "Utility",
        homepage: "https://github.com/kasper24/walltone",
        icon: "assets/icon.png",
        categories: ["Utility"],
        requires: ["nss", "libsecret", "/usr/bin/ffmpeg", "alsa-lib"],
      },
    }),
    new MakerZIP({}),
  ],
  plugins: [
    new VitePlugin({
      build: [
        {
          // `entry` is just an alias for `build.lib.entry` in the corresponding file of `config`.
          entry: "src/electron/main/index.ts",
          config: "vite.main.config.ts",
        },
        {
          entry: "src/electron/preload/index.ts",
          config: "vite.preload.config.ts",
        },
      ],
      renderer: [
        {
          name: "main_window",
          config: "vite.renderer.config.ts",
        },
      ],
    }),
    new FusesPlugin({
      version: FuseVersion.V1,
      [FuseV1Options.RunAsNode]: false,
      [FuseV1Options.EnableCookieEncryption]: true,
      [FuseV1Options.EnableNodeOptionsEnvironmentVariable]: false,
      [FuseV1Options.EnableNodeCliInspectArguments]: false,
      [FuseV1Options.EnableEmbeddedAsarIntegrityValidation]: true,
      [FuseV1Options.OnlyLoadAppFromAsar]: true,
    }),
  ],
};

export default config;
