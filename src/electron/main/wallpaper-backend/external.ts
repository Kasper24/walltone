import { execute, killProcess } from "@electron/main/lib/index.js";
import type {
  ApplyImageWallpaperRequest,
  ApplyVideoWallpaperRequest,
  ApplyWallpaperEngineRequest,
  WallpaperBackend,
} from "./types.js";

export class ExternalWallpaperBackend implements WallpaperBackend {
  readonly id = "external-tools";

  async kill() {
    await killProcess("swaybg");
    await killProcess("mpvpaper");
    await killProcess("linux-wallpaperengine");
  }

  async applyImage(request: ApplyImageWallpaperRequest) {
    const args: string[] = [];

    request.monitors.forEach((monitor) => {
      args.push(
        "--output",
        monitor.id,
        "--image",
        request.imagePath,
        "--mode",
        monitor.scalingMethod || "crop"
      );
    });

    await execute({ command: "swaybg", args, detached: true, logStdout: false });
  }

  async applyVideo(request: ApplyVideoWallpaperRequest) {
    const mpvOptions: string[] = ["loop"];

    if (request.options?.mute) {
      mpvOptions.push("no-audio");
    }

    request.monitors.forEach((monitor) => {
      if (!monitor.scalingMethod) return;

      switch (monitor.scalingMethod) {
        case "fill":
          mpvOptions.push("panscan=1.0");
          break;
        case "fit":
          mpvOptions.push("panscan=0.0");
          break;
        case "stretch":
          mpvOptions.push("keepaspect=no");
          break;
        case "center":
        case "tile":
          break;
      }
    });

    const args: string[] = [];

    if (mpvOptions.length > 0) {
      args.push("-o", mpvOptions.join(" "));
    }

    if (request.monitors.length === 1) {
      args.push(request.monitors[0].id);
    } else {
      args.push("ALL");
    }

    args.push(request.videoPath);

    await execute({ command: "mpvpaper", args, detached: true, logStdout: false });
  }

  async applyWallpaperEngine(request: ApplyWallpaperEngineRequest) {
    const args = [
      ...request.monitors.flatMap((monitor) => [
        "--screen-root",
        monitor.id,
        "--bg",
        request.wallpaperPath,
        "--scaling",
        monitor.scalingMethod || "default",
        ...(request.options?.clamping ? ["--clamp", request.options.clamping] : []),
      ]),
      "--assets-dir",
      request.assetsPath,
    ];

    if (request.options?.silent) {
      args.push("--silent");
    } else if (request.options?.volume !== undefined) {
      args.push("--volume", request.options.volume.toString());
    }

    if (request.options?.noAutomute) {
      args.push("--noautomute");
    }

    if (request.options?.noAudioProcessing) {
      args.push("--no-audio-processing");
    }

    if (request.options?.fps !== undefined) {
      args.push("--fps", request.options.fps.toString());
    }

    if (request.options?.disableMouse) {
      args.push("--disable-mouse");
    }

    if (request.options?.disableParallax) {
      args.push("--disable-parallax");
    }

    if (request.options?.noFullscreenPause) {
      args.push("--no-fullscreen-pause");
    }

    await execute({
      command: "linux-wallpaperengine",
      args,
      detached: true,
      logStdout: false,
    });
  }
}
