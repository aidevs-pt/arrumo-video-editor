"use client";

import { StatusNote } from "@/components/ui/status-note";
import { invoke } from "@tauri-apps/api/core";
import { open as openFiles } from "@tauri-apps/plugin-dialog";
import { AudioLines, Clapperboard, ImageIcon, Images, Info, Music, Upload, WandSparkles, Volume2, X } from "lucide-react";
import { useEffect, useState, type FormEvent } from "react";

import { Alert, AlertDescription } from "@/components/ui/alert";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle, DialogTrigger } from "@/components/ui/dialog";
import { Field, FieldDescription, FieldGroup, FieldLabel } from "@/components/ui/field";
import { Input } from "@/components/ui/input";
import { NativeSelect, NativeSelectOption } from "@/components/ui/native-select";
import { Tabs, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { Textarea } from "@/components/ui/textarea";
import { useLocale } from "@/lib/locale-provider";
import { usePluginText } from "@/lib/plugin-text";

import { AssetPicker } from "./asset-picker";
import { AssetThumbnail } from "./asset-thumbnail";

type Provider = { id: string; name: string };
type Preferences = { available: Provider[]; effective: string[] };
type Kind = "image" | "audio" | "video";
/** What the dialog makes: library kinds, with audio split into voice, music and sound effects. */
type Tab = Kind | "music" | "sound";
type LibraryAsset = { id: number; name: string; kind: Kind };
type BestFor = { en: string; es?: string; pt?: string };
type VideoVariant = { images: [number, number]; videos: [number, number]; minSeconds: number; maxSeconds: number; allowedSeconds: number[]; aspectRatios: string[] };
type VideoModel = { provider: string; id: string; label: string; bestFor?: BestFor; selected: boolean; variants: VideoVariant[] };
type SpeechModel = { provider: string; id: string; label: string; bestFor: BestFor; selected: boolean; maxTextCharacters: number };
type ImageModel = { provider: string; id: string; label: string; bestFor: BestFor; selected: boolean; references: number; aspectRatios: string[] };

const MAX_IMAGE_REFERENCES = 9;
const MAX_VIDEO_REFERENCES = 3;

function fits(variant: VideoVariant, images: number, videos: number) {
  return images >= variant.images[0] && images <= variant.images[1] && videos >= variant.videos[0] && videos <= variant.videos[1];
}

/** Whether some variant could run with the images and videos the library could supply. */
function reachable(model: VideoModel, images: number, videos: number) {
  return model.variants.some((variant) => variant.images[0] <= images && variant.videos[0] <= videos);
}

function takes(model: VideoModel, images: number, videos: number) {
  return model.variants.some((variant) => fits(variant, images, videos));
}

/** The lengths to offer for a variant: the ones it takes, or common lengths within its range. */
function lengthsFor(variant: VideoVariant | undefined) {
  if (!variant) return DURATIONS;
  if (variant.allowedSeconds.length) return variant.allowedSeconds;
  const within = [...new Set([variant.minSeconds, ...COMMON_DURATIONS, variant.maxSeconds])]
    .filter((value) => value >= variant.minSeconds && value <= variant.maxSeconds);
  return within.sort((first, second) => first - second);
}

function nearest(values: number[], target: number) {
  return values.reduce((best, value) => Math.abs(value - target) < Math.abs(best - target) ? value : best, values[0] ?? target);
}

const CAPABILITY: Record<Tab, string> = {
  image: "image-generation", audio: "text-to-speech", music: "music-generation", sound: "sound-effect-generation", video: "video-generation",
};
const DURATIONS = [3, 5, 8, 10, 15];
const COMMON_DURATIONS = [3, 5, 8, 10, 15, 20, 30];
const MUSIC_DURATIONS = [15, 30, 60, 120, 180];
const SOUND_DURATIONS = [1, 2, 3, 5, 10];

const SIZES = [
  { ratio: "16:9", pixels: "1920 × 1080" },
  { ratio: "9:16", pixels: "1080 × 1920" },
  { ratio: "1:1", pixels: "1080 × 1080" },
  { ratio: "4:5", pixels: "1080 × 1350" },
];

/** Describe an image or a clip, or write text to voice, and the workspace's providers make it for the library. */
export function GenerateAssetDialog({ workspaceId, disabled, onCreated, imagesOnly = false }: {
  workspaceId: number;
  disabled?: boolean;
  onCreated: (ids: number[]) => void;
  /** Only images, with the trigger naming the first image provider, as on the brand page. */
  imagesOnly?: boolean;
}) {
  const { locale, messages: { assets: { generate: copy } } } = useLocale();
  const pluginText = usePluginText();
  const [open, setOpen] = useState(false);
  const [kind, setKind] = useState<Tab>("image");
  const made = kind === "music" || kind === "sound";
  const [all, setAll] = useState<Record<string, Preferences>>();
  const providers = all ? all[CAPABILITY[kind]] ?? { available: [], effective: [] } : undefined;
  const [duration, setDuration] = useState(5);
  const [prompt, setPrompt] = useState("");
  const [provider, setProvider] = useState("");
  const [ratio, setRatio] = useState("16:9");
  const [count, setCount] = useState(1);
  const [notes, setNotes] = useState("");
  const [pending, setPending] = useState(false);
  const [problem, setProblem] = useState<string>();
  const [library, setLibrary] = useState<LibraryAsset[]>([]);
  const [references, setReferences] = useState<number[]>([]);
  const [picking, setPicking] = useState(false);
  const [models, setModels] = useState<VideoModel[]>([]);
  const [imageModels, setImageModels] = useState<ImageModel[]>([]);
  const [speechModels, setSpeechModels] = useState<SpeechModel[]>([]);
  const [model, setModel] = useState("");

  useEffect(() => {
    if (!open && !imagesOnly) return;
    Promise.all([
      invoke<Record<string, Preferences>>("list_provider_preferences", { workspaceId }),
      invoke<string[]>("list_ready_plugins", { workspaceId }),
    ]).then(([preferences, ready]) => setAll(Object.fromEntries(Object.entries(preferences).map(([capability, entry]) =>
      [capability, { available: entry.available.filter((item) => ready.includes(item.id)), effective: entry.effective.filter((id) => ready.includes(id)) }]))), () => setAll({}));
  }, [imagesOnly, open, workspaceId]);

  useEffect(() => {
    if (!open) return;
    invoke<LibraryAsset[]>("list_assets", { workspaceId }).then(setLibrary, () => setLibrary([]));
    if (!imagesOnly) invoke<VideoModel[]>("list_video_models", { workspaceId }).then(setModels, () => setModels([]));
    invoke<ImageModel[]>("list_image_models", { workspaceId }).then(setImageModels, () => setImageModels([]));
    if (!imagesOnly) invoke<SpeechModel[]>("list_speech_models", { workspaceId }).then(setSpeechModels, () => setSpeechModels([]));
  }, [imagesOnly, open, workspaceId]);

  const name = (entry: Provider) => pluginText.name(entry.id, entry.name);
  const inOrder = providers?.effective.map((id) => providers.available.find((entry) => entry.id === id)).filter((entry): entry is Provider => !!entry) ?? [];
  const none = providers !== undefined && inOrder.length === 0 && !provider;
  const choices = library.filter((asset) => asset.kind === "image" || (kind === "video" && asset.kind === "video"));
  const chosen = references.filter((id) => choices.some((asset) => asset.id === id));
  const imageCount = chosen.filter((id) => choices.find((asset) => asset.id === id)?.kind === "image").length;
  const videoCount = chosen.length - imageCount;
  const videoProvider = provider || inOrder[0]?.id || "";
  const libraryImages = Math.min(MAX_IMAGE_REFERENCES, library.filter((asset) => asset.kind === "image").length);
  const libraryVideos = Math.min(MAX_VIDEO_REFERENCES, library.filter((asset) => asset.kind === "video").length);
  const providerModels = models.filter((entry) => entry.provider === videoProvider && entry.id && reachable(entry, libraryImages, libraryVideos));
  const activeModel = providerModels.find((entry) => entry.id === model) ?? providerModels.find((entry) => entry.selected) ?? providerModels[0];
  const fitting = providerModels.filter((entry) => takes(entry, imageCount, videoCount));
  const unfit = kind === "video" && activeModel !== undefined && !takes(activeModel, imageCount, videoCount);
  // The model takes no variant with this few references: say what it needs rather than "can't use".
  const smallest = activeModel?.variants.reduce((best, entry) => entry.images[0] + entry.videos[0] < best.images[0] + best.videos[0] ? entry : best);
  const needs = unfit && !!activeModel && activeModel.variants.every((entry) => entry.images[0] > imageCount || entry.videos[0] > videoCount);
  const needsText = !smallest ? "" : smallest.videos[0] > videoCount
    ? (smallest.images[0] ? copy.modelNeedsVideoAndImages.replace("{count}", String(smallest.images[0])) : copy.modelNeedsVideo)
    : smallest.images[0] === 1 ? copy.modelNeedsImage : copy.modelNeedsImages.replace("{count}", String(smallest.images[0]));
  const unsupported = kind === "video" && chosen.length > 0 && providerModels.length === 0 && models.some((entry) => entry.provider === videoProvider);
  const variant = activeModel?.variants.find((entry) => fits(entry, imageCount, videoCount)) ?? activeModel?.variants[0];
  const followsVideo = variant !== undefined && variant.maxSeconds === 0;
  const lengths = lengthsFor(variant);
  const length = nearest(lengths, duration);
  const wrongRatio = kind === "video" && !unfit && !!variant?.aspectRatios.length && !variant.aspectRatios.includes(ratio);
  const imageProviderModels = imageModels.filter((entry) => entry.provider === videoProvider);
  const activeImageModel = imageProviderModels.find((entry) => entry.id === model) ?? imageProviderModels.find((entry) => entry.selected);
  const speechProviderModels = speechModels.filter((entry) => entry.provider === videoProvider);
  const activeSpeechModel = speechProviderModels.find((entry) => entry.id === model) ?? speechProviderModels.find((entry) => entry.selected);
  const pickable = kind === "video" ? providerModels : kind === "image" ? imageProviderModels : kind === "audio" ? speechProviderModels : [];
  const shown = kind === "video" ? activeModel : kind === "image" ? activeImageModel : kind === "audio" ? activeSpeechModel : undefined;
  const speechLimit = Math.min(5000, activeSpeechModel?.maxTextCharacters ?? 5000);
  const prettify = (id: string) => id.replace(/-/g, " ").replace(/\b([a-z])/g, (letter) => letter.toUpperCase()).replace(/ Std$/, " Standard");
  const modelName = (id: string) => pickable.find((entry) => entry.id === id)?.label || prettify(id);
  const bestFor = (text?: BestFor) => text && (text[locale as keyof BestFor] ?? text.en);

  const [uploading, setUploading] = useState(false);

  async function uploadReferences() {
    const picked = await openFiles({
      multiple: true, title: copy.uploadReferences,
      filters: [{ name: copy.references, extensions: kind === "video" ? ["png", "jpg", "jpeg", "webp", "mp4", "mov", "webm"] : ["png", "jpg", "jpeg", "webp"] }],
    }).catch(() => null);
    if (!picked?.length) return;
    setUploading(true);
    setProblem(undefined);
    const added: LibraryAsset[] = [];
    for (const source of picked) {
      try {
        added.push(await invoke<LibraryAsset>("import_asset", { workspaceId, source }));
      } catch {
        setProblem(copy.uploadFailed);
      }
    }
    setUploading(false);
    if (!added.length) return;
    setLibrary((current) => [...current, ...added]);
    for (const asset of added) toggleReference(asset);
    onCreated(added.map((asset) => asset.id));
  }

  function toggleReference(asset: LibraryAsset) {
    setProblem(undefined);
    setReferences((current) => {
      if (current.includes(asset.id)) return current.filter((id) => id !== asset.id);
      const same = current.filter((id) => library.find((entry) => entry.id === id)?.kind === asset.kind).length;
      if (same >= (asset.kind === "video" ? MAX_VIDEO_REFERENCES : MAX_IMAGE_REFERENCES)) return current;
      return [...current, asset.id];
    });
  }

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (pending || !prompt.trim()) return;
    setPending(true);
    setProblem(undefined);
    try {
      if (kind === "image") {
        onCreated(await invoke<number[]>("generate_library_images", {
          workspaceId, prompt: prompt.trim(), aspectRatio: ratio, count, notes: notes.trim(),
          provider: provider || inOrder[0]?.id || null, model: model || null, references: chosen,
        }));
      } else if (kind === "video") {
        onCreated([await invoke<number>("generate_library_video", {
          workspaceId, prompt: prompt.trim(), aspectRatio: ratio, durationSeconds: followsVideo ? null : length, notes: notes.trim(),
          provider: provider || inOrder[0]?.id || null, model: model || activeModel?.id || null, references: chosen,
        })]);
      } else if (made) {
        onCreated([await invoke<number>("generate_library_audio", {
          workspaceId, kind: kind === "music" ? "music" : "sound-effect", prompt: prompt.trim(), seconds: duration,
          notes: notes.trim(), provider: provider || inOrder[0]?.id || null, label: kind === "music" ? copy.music : copy.sound,
        })]);
      } else {
        onCreated([await invoke<number>("generate_library_speech", {
          workspaceId, text: prompt.trim(), notes: notes.trim(),
          provider: provider || inOrder[0]?.id || null, model: model || null,
        })]);
      }
      setOpen(false);
      setPrompt("");
      setNotes("");
      setReferences([]);
    } catch (error) {
      setProblem(typeof error === "string" ? error : copy.error);
    } finally {
      setPending(false);
    }
  }

  return <Dialog open={open} onOpenChange={(next) => { if (!pending) setOpen(next); }}>
    <DialogTrigger asChild>
      <Button variant="outline" disabled={disabled}><WandSparkles data-icon="inline-start" />
        {imagesOnly && inOrder[0] ? copy.openWith.replace("{provider}", name(inOrder[0])) : copy.open}</Button>
    </DialogTrigger>
    <DialogContent className="max-h-[calc(100dvh-2rem)] overflow-y-auto sm:max-w-xl">
      <DialogHeader>
        <DialogTitle>{imagesOnly ? copy.styleTitle : copy.title}</DialogTitle>
        <DialogDescription>{imagesOnly ? copy.styleDescription : copy.description}</DialogDescription>
      </DialogHeader>
      <form onSubmit={submit}>
        <FieldGroup>
          {!imagesOnly && <Tabs value={kind} onValueChange={(value) => { const next = value as Tab; setKind(next); if (next === "video" && ratio === "4:5") setRatio("16:9"); setDuration(next === "music" ? 30 : next === "sound" ? 3 : 5); setProvider(""); setModel(""); setProblem(undefined); }}>
            <TabsList className="w-full justify-start">
              <TabsTrigger value="image" disabled={pending} className="flex-none"><ImageIcon data-icon="inline-start" />{copy.image}</TabsTrigger>
              <TabsTrigger value="audio" disabled={pending} className="flex-none"><AudioLines data-icon="inline-start" />{copy.audio}</TabsTrigger>
              <TabsTrigger value="music" disabled={pending} className="flex-none"><Music data-icon="inline-start" />{copy.music}</TabsTrigger>
              <TabsTrigger value="sound" disabled={pending} className="flex-none"><Volume2 data-icon="inline-start" />{copy.sound}</TabsTrigger>
              <TabsTrigger value="video" disabled={pending} className="flex-none"><Clapperboard data-icon="inline-start" />{copy.video}</TabsTrigger>
            </TabsList>
          </Tabs>}
          <Field data-disabled={pending}>
            <FieldLabel htmlFor="generate-prompt">{kind === "audio" ? copy.speechText : copy.prompt}</FieldLabel>
            <Textarea id="generate-prompt" value={prompt} onChange={(event) => setPrompt(event.target.value)} disabled={pending}
              placeholder={kind === "image" ? copy.promptPlaceholder : kind === "video" ? copy.videoPlaceholder : kind === "music" ? copy.musicPlaceholder : kind === "sound" ? copy.soundPlaceholder : copy.speechPlaceholder}
              maxLength={kind === "image" ? 4000 : kind === "video" ? 2500 : kind === "music" ? 2000 : kind === "sound" ? 1000 : speechLimit} className="min-h-24" required />
          </Field>
          <div className={kind === "audio" ? "grid gap-4" : made ? "grid gap-4 sm:grid-cols-[1fr_8rem]" : "grid gap-4 sm:grid-cols-[1fr_1fr_6rem]"}>
            <Field data-disabled={pending}>
              <FieldLabel htmlFor="generate-provider">{copy.provider}</FieldLabel>
              <NativeSelect id="generate-provider" value={provider} disabled={pending} onChange={(event) => { setProvider(event.target.value); setModel(""); }}>
                <NativeSelectOption value="">{inOrder[0] ? copy.firstAvailable.replace("{provider}", name(inOrder[0])) : copy.defaultOrder}</NativeSelectOption>
                {providers?.available.map((entry) => <NativeSelectOption key={entry.id} value={entry.id}>{name(entry)}</NativeSelectOption>)}
              </NativeSelect>
            </Field>
            {made && <Field data-disabled={pending}>
              <FieldLabel htmlFor="generate-length">{copy.length}</FieldLabel>
              <NativeSelect id="generate-length" value={duration} disabled={pending} onChange={(event) => setDuration(Number(event.target.value))}>
                {(kind === "music" ? MUSIC_DURATIONS : SOUND_DURATIONS).map((value) => <NativeSelectOption key={value} value={value}>
                  {value >= 60 ? copy.minutes.replace("{count}", String(value / 60)) : copy.seconds.replace("{count}", String(value))}</NativeSelectOption>)}
              </NativeSelect>
            </Field>}
            {kind !== "audio" && !made && <><Field data-disabled={pending}>
              <FieldLabel htmlFor="generate-size">{copy.size}</FieldLabel>
              <NativeSelect id="generate-size" value={ratio} disabled={pending} onChange={(event) => setRatio(event.target.value)}>
                {SIZES.filter((size) => kind === "image" || size.ratio !== "4:5").map((size) => <NativeSelectOption key={size.ratio} value={size.ratio}>{kind === "image" ? `${size.ratio}, ${size.pixels}` : size.ratio}</NativeSelectOption>)}
              </NativeSelect>
            </Field>
            {kind === "image" ? <Field data-disabled={pending}>
              <FieldLabel htmlFor="generate-count">{copy.variations}</FieldLabel>
              <NativeSelect id="generate-count" value={count} disabled={pending} onChange={(event) => setCount(Number(event.target.value))}>
                {[1, 2, 3, 4].map((value) => <NativeSelectOption key={value} value={value}>{value}</NativeSelectOption>)}
              </NativeSelect>
            </Field> : <Field data-disabled={pending || followsVideo}>
              <FieldLabel htmlFor="generate-length">{copy.length}</FieldLabel>
              <NativeSelect id="generate-length" value={followsVideo ? "" : length} disabled={pending || followsVideo} onChange={(event) => setDuration(Number(event.target.value))}>
                {followsVideo ? <NativeSelectOption value="">{copy.lengthFollowsVideo}</NativeSelectOption>
                  : lengths.map((value) => <NativeSelectOption key={value} value={value}>{copy.seconds.replace("{count}", String(value))}</NativeSelectOption>)}
              </NativeSelect>
            </Field>}</>}
          </div>
          {pickable.length > 0 && !imagesOnly && <Field data-disabled={pending}>
            <FieldLabel htmlFor="generate-model">{copy.model}</FieldLabel>
            <NativeSelect id="generate-model" value={model} disabled={pending} onChange={(event) => setModel(event.target.value)} aria-describedby="generate-model-best">
              <NativeSelectOption value="">{copy.modelDefault.replace("{model}", modelName(pickable.find((entry) => entry.selected)?.id ?? pickable[0].id))}</NativeSelectOption>
              {pickable.map((entry) => <NativeSelectOption key={entry.id} value={entry.id}>{modelName(entry.id)}</NativeSelectOption>)}
            </NativeSelect>
            {bestFor(shown?.bestFor) && <FieldDescription id="generate-model-best">{copy.bestFor.replace("{text}", bestFor(shown?.bestFor) ?? "")}</FieldDescription>}
          </Field>}
          {kind !== "audio" && !made && !imagesOnly && <Field data-disabled={pending}>
            <FieldLabel id="generate-references">{copy.references}</FieldLabel>
            <div className="flex flex-wrap items-start justify-between gap-2">
              <FieldDescription className="min-w-0 flex-1">{kind === "video" ? copy.referencesVideoHint : copy.referencesImageHint}</FieldDescription>
              <Button type="button" variant="outline" size="sm" disabled={pending || uploading} onClick={() => void uploadReferences()}>
                <Upload data-icon="inline-start" />{uploading ? copy.uploading : copy.uploadReferences}
              </Button>
            </div>
            {chosen.length > 0 && <ul aria-labelledby="generate-references" className="grid grid-cols-[repeat(auto-fill,minmax(6.5rem,1fr))] gap-2">
              {chosen.map((id) => {
                const asset = library.find((entry) => entry.id === id);
                return asset && <li key={id} className="relative min-w-0">
                  <AssetThumbnail workspaceId={workspaceId} assetId={asset.id} kind={asset.kind} fit="contain" transparency={asset.kind === "image"} className="aspect-square w-full" />
                  <span className="mt-1 block truncate text-xs text-muted-foreground" title={asset.name}>{asset.name}</span>
                  <Button type="button" variant="secondary" size="icon-xs" className="absolute end-1 top-1" disabled={pending}
                    aria-label={copy.removeReference.replace("{name}", asset.name)} onClick={() => toggleReference(asset)}><X /></Button>
                </li>;
              })}
            </ul>}
            {choices.length ? <Button type="button" variant="outline" size="sm" className="w-fit" disabled={pending} onClick={() => setPicking(true)}>
              <Images data-icon="inline-start" />{copy.chooseReferences}
            </Button> : <p className="text-sm text-muted-foreground">{copy.referencesNoneUpload}</p>}
            <AssetPicker workspaceId={workspaceId} open={picking} onOpenChange={setPicking} title={copy.references}
              description={kind === "video" ? copy.referencesVideoHint : copy.referencesImageHint}
              kinds={kind === "video" ? ["image", "video"] : ["image"]} multiple value={chosen}
              limits={{ image: MAX_IMAGE_REFERENCES, video: MAX_VIDEO_REFERENCES }}
              onConfirm={(ids) => { setProblem(undefined); setReferences(ids); }} />
          </Field>}
          {unfit && activeModel && <Alert role="status"><Info /><AlertDescription>{(needs ? (fitting.length ? `${needsText} ${copy.orChoose}` : needsText) : fitting.length ? copy.modelCantTake : copy.noModelTakes)
            .replace("{model}", modelName(activeModel.id)).replace("{models}", new Intl.ListFormat(locale, { type: "disjunction" }).format(fitting.map((entry) => modelName(entry.id))))}</AlertDescription></Alert>}
          {unsupported && <Alert role="status"><Info /><AlertDescription>{copy.noReferencesHere}</AlertDescription></Alert>}
          {wrongRatio && variant && activeModel && <Alert role="status"><Info /><AlertDescription>{copy.modelRatios
            .replace("{model}", modelName(activeModel.id)).replace("{ratios}", new Intl.ListFormat(locale, { type: "conjunction" }).format(variant.aspectRatios))}</AlertDescription></Alert>}
          {kind === "image" && activeImageModel && imageCount > activeImageModel.references && <Alert role="status"><Info /><AlertDescription>
            {(activeImageModel.references ? copy.imageModelReferences : copy.imageModelNoReferences)
              .replace("{model}", activeImageModel.label).replace("{count}", String(activeImageModel.references))}</AlertDescription></Alert>}
          <Field data-disabled={pending}>
            <FieldLabel htmlFor="generate-notes">{copy.notes}</FieldLabel>
            <Input id="generate-notes" value={notes} onChange={(event) => setNotes(event.target.value)} disabled={pending}
              placeholder={copy.notesPlaceholder} maxLength={8000} aria-describedby="generate-notes-hint" />
            <FieldDescription id="generate-notes-hint">{copy.notesHint}</FieldDescription>
          </Field>
          {none && <Alert><Info /><AlertDescription>{kind === "image" ? copy.noProvider : kind === "video" ? copy.noVideoProvider : made ? copy.noAudioProvider : copy.noSpeechProvider}</AlertDescription></Alert>}
          {problem && <Alert variant="destructive" role="alert"><AlertDescription>{problem}</AlertDescription></Alert>}
          {pending && <StatusNote>{kind === "video" ? copy.videoPendingHint : made ? copy.audioPendingHint : copy.pendingHint}</StatusNote>}
          <DialogFooter>
            <Button type="button" variant="outline" disabled={pending} onClick={() => setOpen(false)}>{copy.cancel}</Button>
            <Button type="submit" disabled={pending || !prompt.trim() || none || unfit || unsupported || wrongRatio}>
              {pending ? copy.generating : kind === "audio" || made ? copy.submitAudio : kind === "video" ? copy.submitVideo : count === 1 ? copy.submitOne : copy.submitMany.replace("{count}", String(count))}
            </Button>
          </DialogFooter>
        </FieldGroup>
      </form>
    </DialogContent>
  </Dialog>;
}
