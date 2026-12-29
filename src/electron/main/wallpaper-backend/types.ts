export type MonitorTarget = {
  id: string;
  name?: string;
  x?: number;
  y?: number;
  width?: number;
  height?: number;
  scale?: number;
  scalingMethod?: string;
};

export type VideoWallpaperOptions = {
  mute?: boolean;
};

export type WallpaperEngineOptions = {
  silent?: boolean;
  volume?: number;
  noAutomute?: boolean;
  noAudioProcessing?: boolean;
  fps?: number;
  clamping?: string;
  disableMouse?: boolean;
  disableParallax?: boolean;
  noFullscreenPause?: boolean;
};

export type ApplyImageWallpaperRequest = {
  imagePath: string;
  monitors: MonitorTarget[];
};

export type ApplyVideoWallpaperRequest = {
  videoPath: string;
  monitors: MonitorTarget[];
  options?: VideoWallpaperOptions;
};

export type ApplyWallpaperEngineRequest = {
  wallpaperPath: string;
  monitors: MonitorTarget[];
  assetsPath: string;
  options?: WallpaperEngineOptions;
};

export interface WallpaperBackend {
  readonly id: string;
  kill(): Promise<void>;
  applyImage(request: ApplyImageWallpaperRequest): Promise<void>;
  applyVideo(request: ApplyVideoWallpaperRequest): Promise<void>;
  applyWallpaperEngine(request: ApplyWallpaperEngineRequest): Promise<void>;
}
