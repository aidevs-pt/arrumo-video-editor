import { invoke } from "@tauri-apps/api/core";
import { AudioLines, Film, ImageIcon } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { cn } from "@/lib/utils";

type MediaKind = "image" | "audio" | "video";

const icons = { image: ImageIcon, audio: AudioLines, video: Film };
const TRANSPARENCY =
  "repeating-conic-gradient(color-mix(in oklab, var(--muted), var(--foreground) 38%) 0% 25%, color-mix(in oklab, var(--muted), var(--foreground) 50%) 0% 50%) 50% / 16px 16px";

/** Library thumbnails: images are checked once loaded. Transparent ones (logos, marks) show whole
 * over a checkerboard, ones far from the box's shape (wordmarks) show whole on the plain tile, and
 * photos, screenshots and video stills fill the box. */
export function libraryFit(asset: { kind: "image" | "audio" | "video" }) {
  return asset.kind === "image" ? { fit: "auto" } as const : {};
}

/** True when the image has see-through pixels, sampled on a small canvas. */
function hasTransparency(image: HTMLImageElement) {
  try {
    const canvas = document.createElement("canvas");
    canvas.width = canvas.height = 24;
    const context = canvas.getContext("2d", { willReadFrequently: true });
    if (!context) return true;
    context.drawImage(image, 0, 0, 24, 24);
    const data = context.getImageData(0, 0, 24, 24).data;
    for (let index = 3; index < data.length; index += 4) if (data[index] < 250) return true;
    return false;
  } catch {
    return true;
  }
}

export function AssetThumbnail({ workspaceId, assetId, kind, className, fit = "cover", transparency = false }: {
  workspaceId: number;
  assetId: number;
  kind: MediaKind;
  className?: string;
  /** `contain` shows the whole image, for logos and marks that must never be cropped; `auto`
   * contains (with the checkerboard) only images that turn out to be transparent. */
  fit?: "cover" | "contain" | "auto";
  /** A checkerboard behind the image, so white marks on transparent backgrounds stay visible. */
  transparency?: boolean;
}) {
  const element = useRef<HTMLDivElement>(null);
  const [url, setUrl] = useState<string>();
  const [look, setLook] = useState<{ seeThrough: boolean; offShape: boolean }>();
  const Icon = icons[kind];
  const contain = fit === "contain" || (fit === "auto" && !!look && (look.seeThrough || look.offShape));
  const checker = fit === "auto" ? !!look?.seeThrough : transparency;

  useEffect(() => {
    if (kind === "audio" || !element.current) return;
    let active = true;
    const observer = new IntersectionObserver(([entry]) => {
      if (!entry.isIntersecting) return;
      observer.disconnect();
      invoke<string | null>(kind === "image" ? "preview_workspace_image" : "preview_workspace_video_frame", { workspaceId, assetId }).then(
        (value) => { if (active && value) setUrl(value); },
        () => {},
      );
    }, { rootMargin: "120px" });
    observer.observe(element.current);
    return () => { active = false; observer.disconnect(); };
  }, [assetId, kind, workspaceId]);

  return (
    <div ref={element} aria-hidden="true" className={cn("relative grid aspect-video place-items-center overflow-hidden rounded-thumb bg-muted", className)}
      style={url && checker ? { background: TRANSPARENCY } : undefined}>
      {url ? (
        // Managed local preview provided by the desktop host.
        // eslint-disable-next-line @next/next/no-img-element
        <img src={url} alt="" onError={() => setUrl(undefined)}
          onLoad={fit === "auto" ? (event) => {
            const image = event.currentTarget;
            const box = image.parentElement!.getBoundingClientRect();
            // More than half again wider or taller than the box: cover would cut away most of it.
            const shape = (image.naturalWidth / image.naturalHeight) / (box.width / box.height);
            setLook({ seeThrough: hasTransparency(image), offShape: shape > 1.5 || shape < 1 / 1.5 });
          } : undefined}
          className={cn("absolute inset-0 size-full", contain ? "object-contain" : "object-cover", fit === "auto" && !look && "opacity-0")} />
      ) : <Icon className="size-6 text-muted-foreground" />}
    </div>
  );
}

/** Plays a video or audio asset, with the video's still as its poster until it plays. */
export function AssetPlayer({ workspaceId, assetId, kind, label }: {
  workspaceId: number;
  assetId: number;
  kind: "audio" | "video";
  label: string;
}) {
  const [url, setUrl] = useState<string>();
  const [poster, setPoster] = useState<string>();
  const [failed, setFailed] = useState(false);

  useEffect(() => {
    let active = true;
    invoke<string>("preview_workspace_media", { workspaceId, assetId, kind })
      .then((value) => { if (active) setUrl(value); }, () => { if (active) setFailed(true); });
    if (kind === "video") {
      invoke<string>("preview_workspace_video_frame", { workspaceId, assetId })
        .then((value) => { if (active) setPoster(value); }, () => {});
    }
    return () => { active = false; };
  }, [assetId, kind, workspaceId]);

  if (failed || !url) return <AssetThumbnail workspaceId={workspaceId} assetId={assetId} kind={kind} className="aspect-video w-full" />;
  return kind === "video"
    ? <video src={url} poster={poster} aria-label={label} controls playsInline preload="metadata"
        className="aspect-video w-full rounded-thumb bg-ink object-contain" onError={() => setFailed(true)} />
    : <audio src={url} aria-label={label} controls preload="metadata" className="w-full" onError={() => setFailed(true)} />;
}
