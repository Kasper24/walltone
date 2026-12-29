import path from "path";
import { promises as fs } from "fs";
import { TRPCError } from "@trpc/server";
import { execute, santize, renderString } from "@electron/main/lib/index.js";
import { getWallpaperBackend } from "@electron/main/wallpaper-backend/index.js";
import { runtimeClient } from "@electron/main/wallpaper-backend/runtime-client.js";
import { caller } from "@electron/main/trpc/routes/index.js";
import { type SettingsSchema } from "@electron/main/trpc/routes/settings/index.js";
import { cageScreenshotPath } from "@electron/main/lib/paths.js";
import { type SetWallpaperInput } from "./types.js";
import { eventsEmitter } from "@electron/main/trpc/index.js";

const getMonitors = async () => {
  return (await caller.monitor.search()).map((monitor) => ({
    id: monitor.id,
    name: monitor.name,
    x: monitor.x,
    y: monitor.y,
    width: monitor.width,
    height: monitor.height,
    scale: monitor.scale,
  }));
};

const wallpaperBackend = getWallpaperBackend();

const killWallpaperProcesses = async () => {
  await wallpaperBackend.kill();
};

const saveLastWallpaper = async (input: SetWallpaperInput) => {
  await caller.settings.set({
    key: "internal.lastWallpaper",
    value: Object.fromEntries(input.monitors.map((monitor) => [monitor.id, input])),
  });
};

const screenshotWallpaper = async (input: SetWallpaperInput) => {
  if (input.type === "image") {
    await renderWallpaperPreview(input);
    await copyWallpaperToDestinations(input.id, input.name, cageScreenshotPath);
  } else if (input.type === "video") {
    await renderWallpaperPreview(input);
    await copyWallpaperToDestinations(input.id, input.name, cageScreenshotPath);
  } else if (input.type === "wallpaper-engine") {
    const assetsPath = await caller.settings.get({
      key: "wallpaperSources.wallpaperEngineAssetsFolder",
    });

    if (typeof assetsPath !== "string" || !assetsPath) {
      throw new TRPCError({
        code: "INTERNAL_SERVER_ERROR",
        message: "Wallpaper Engine assets folder is not set.",
      });
    }

    await renderWallpaperEnginePreview(input.applyPath, assetsPath);
    await copyWallpaperToDestinations(input.id, input.name, cageScreenshotPath);
  }
};

const renderWallpaperPreview = async (input: SetWallpaperInput) => {
  await runtimeClient.request("preview", {
    source: { kind: input.type, path: input.applyPath },
    scaling: input.monitors[0]?.scalingMethod,
    width: 1280,
    height: 720,
    path: cageScreenshotPath,
  });
};

const setWallpaper = async (input: SetWallpaperInput) => {
  try {
    if (input.type === "image") {
      await wallpaperBackend.applyImage({
        imagePath: input.applyPath,
        monitors: input.monitors,
      });
    } else if (input.type === "video") {
      await wallpaperBackend.applyVideo({
        videoPath: input.applyPath,
        monitors: input.monitors,
        options: input.videoOptions,
      });
    } else if (input.type === "wallpaper-engine") {
      const assetsPath = await caller.settings.get({
        key: "wallpaperSources.wallpaperEngineAssetsFolder",
      });

      if (typeof assetsPath !== "string" || !assetsPath) {
        throw new TRPCError({
          code: "INTERNAL_SERVER_ERROR",
          message: "Wallpaper Engine assets folder is not set.",
        });
      }

      await wallpaperBackend.applyWallpaperEngine({
        wallpaperPath: input.applyPath,
        monitors: input.monitors,
        assetsPath,
        options: input.wallpaperEngineOptions,
      });
    }
  } catch (error) {
    eventsEmitter.emit("wallpaper-error", error instanceof Error ? error.message : "Unknown error");
  }
};

const renderWallpaperEnginePreview = async (wallpaperPath: string, assetsPath: string) => {
  await fs.mkdir(path.dirname(cageScreenshotPath), { recursive: true });

  await execute({
    command: "linux-wallpaperengine",
    args: [
      "--silent",
      "--fps",
      "1",
      "--assets-dir",
      assetsPath,
      "--window",
      "0x0x1280x720",
      "--screenshot",
      cageScreenshotPath,
      wallpaperPath,
    ],
  });
};

const copyWallpaperToDestinations = async (
  wallpaperId: string,
  wallpaperName: string,
  wallpaperPath: string
) => {
  const wallpaperDestinations = (await caller.settings.get({
    key: "themeOutput.wallpaperCopyDestinations",
  })) as SettingsSchema["themeOutput"]["wallpaperCopyDestinations"];

  await Promise.all(
    wallpaperDestinations.map(async (destination) => {
      destination = await renderString(destination, {
        wallpaper: {
          id: santize(wallpaperId),
          name: santize(wallpaperName),
        },
      });
      await fs.mkdir(path.dirname(destination), { recursive: true });
      await fs.copyFile(wallpaperPath, destination);
    })
  );
};

export {
  getMonitors,
  saveLastWallpaper,
  killWallpaperProcesses,
  screenshotWallpaper,
  setWallpaper,
};
