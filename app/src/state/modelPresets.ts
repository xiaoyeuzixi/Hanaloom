import {
  type Member,
  type ModelPresetMatch,
  type NativeProfile,
  type Provider,
  type ReasoningEffort,
  type ReasoningPreset,
  reasoningPresets,
} from "../generated/contracts";

export type PresetIndex = Record<string, Record<string, ModelPresetMatch>>;

export function currentToolProfile(runtime: string, profiles: NativeProfile[]) {
  return profiles.find(
    (profile) => profile.runtimeId === runtime && profile.importable && profile.model,
  );
}

export function memberModel(
  member: Member,
  providers: Provider[],
  profiles: NativeProfile[],
  matches: PresetIndex,
  entries: ReasoningPreset[] = reasoningPresets,
) {
  const provider = providers.find((p) => p.id === member.model?.providerId);
  const profile = member.model
    ? undefined
    : member.nativeModel
      ? profiles.find((p) => p.id === member.nativeModel?.profileId)
      : undefined;
  const modelId = member.model?.modelId ?? member.nativeModel?.modelId ?? profile?.model ?? "";
  const entry = (provider ?? profile)?.models.find((m) => m.id === modelId);
  const match = provider ? matches[provider.id]?.[modelId] : profile?.presetMatches[modelId];
  const current = match?.current;
  const preset =
    current?.presetId && current.origin !== "contextOnly"
      ? entries.find((p) => p.id === current.presetId)
      : undefined;
  return { modelId, profile, provider, entry, preset };
}

export function selectableEfforts(
  adapter: ReasoningEffort[],
  declared: ReasoningEffort[] | undefined,
  official: ReasoningEffort[] | undefined,
): ReasoningEffort[] {
  const supported = adapter.filter(
    (effort) =>
      (!declared?.length || declared.includes(effort)) &&
      (!official?.length || official.includes(effort)),
  );
  const extreme = (["xhigh", "max", "ultra"] as const).find((effort) => supported.includes(effort));
  return [
    "officialDefault",
    ...supported.filter((effort) => effort === "low" || effort === "high" || effort === extreme),
  ];
}
