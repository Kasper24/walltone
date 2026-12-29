import type {
  ApplyImageWallpaperRequest,
  ApplyVideoWallpaperRequest,
  ApplyWallpaperEngineRequest,
  WallpaperBackend,
} from "./types.js";
import { killProcess } from "@electron/main/lib/index.js";
import { ExternalWallpaperBackend } from "./external.js";
import { runtimeClient } from "./runtime-client.js";
import { toRuntimeTargets, type RuntimeScene } from "./runtime-protocol.js";

export class RuntimeWallpaperBackend implements WallpaperBackend {
  readonly id = "walltone-runtime";
  private readonly wallpaperEngineBackend = new ExternalWallpaperBackend();

  async kill() {
    await Promise.all([
      runtimeClient.requestIfRunning("clear"),
      killProcess("linux-wallpaperengine"),
    ]);
  }

  async applyImage(request: ApplyImageWallpaperRequest) {
    await this.setScene({
      source: { kind: "image", path: request.imagePath },
      outputs: toRuntimeTargets(request.monitors),
    });
  }

  async applyVideo(request: ApplyVideoWallpaperRequest) {
    await this.setScene({
      source: { kind: "video", path: request.videoPath },
      outputs: toRuntimeTargets(request.monitors),
      mute: request.options?.mute ?? false,
    });
  }

  async applyWallpaperEngine(request: ApplyWallpaperEngineRequest) {
    await killProcess("linux-wallpaperengine");
    await this.wallpaperEngineBackend.applyWallpaperEngine(request);
    // Otherwise it would come back the next time the daemon starts.
    await runtimeClient.requestIfRunning("clear", {
      outputs: request.monitors.map((monitor) => monitor.id),
    });
  }

  private async setScene(scene: RuntimeScene) {
    // The old wallpaper stays until the new one has loaded, and they blend.
    await runtimeClient.request("set", scene);
    await killProcess("linux-wallpaperengine");
  }
}
