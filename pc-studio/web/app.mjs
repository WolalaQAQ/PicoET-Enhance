import {DIAGNOSTIC_GROUPS, errorMessage, initialLanguage, LANGUAGE_KEY, messages, MORPH_GROUPS, PINNED_CHANNELS_KEY} from "./i18n.mjs";

const VOICE_ENABLED_KEY = "pico-mouth-voice-enabled";
const TEXT_FIELDS = ["headset_host", "model_path", "device", "replay_path"];
const FILTER_NUMBER_FIELDS = ["filter_min_cutoff", "filter_beta", "filter_d_cutoff"];
const NUMBER_FIELDS = ["headset_port", "eye_left_port", "eye_right_port", "stale_ms", "preview_fps", "inference_fps", "gpu_device_id", "cpu_threads", "output_port", ...FILTER_NUMBER_FIELDS];
const CHECK_FIELDS = ["output_enabled", "filter_enabled"];
const RELAY_OPTION_IDS = ["cymple-host", "cymple-port", "cymple-left-port", "cymple-right-port", "cymple-left-rotate", "cymple-left-hflip", "cymple-left-vflip", "cymple-right-rotate", "cymple-right-hflip", "cymple-right-vflip"];
export const PRIMARY_CHANNELS = ["JawOpen", "MouthClose", "MouthPucker", "LipFunnelLower", "MouthSmileL", "MouthSmileR", "MouthRollLower", "TongueOut"];
export const EXPRESSION_POLL_MS = 33;
export const STOCK_CHANNELS = ["CheekPuff", "CheekSquintL", "CheekSquintR", "JawForward", "JawLeft", "JawOpen", "JawRight", "MouthClose", "MouthDimpleL", "MouthDimpleR", "MouthFrownL", "MouthFrownR", "MouthFunnel", "MouthLeft", "MouthLowerDownL", "MouthLowerDownR", "MouthPressL", "MouthPressR", "MouthPucker", "MouthRight", "MouthRollLower", "MouthRollUpper", "MouthShrugLower", "MouthShrugUpper", "MouthSmileL", "MouthSmileR", "MouthStretchL", "MouthStretchR", "MouthUpperUpL", "MouthUpperUpR", "NoseSneerL", "NoseSneerR", "TongueOut"];
export const CURATED_MODEL_TARGETS = [
  "TongueLeft", "TongueRight", "TongueUp", "TongueDown", "TongueRoll",
  "CheekSuckLeft", "CheekSuckRight", "MouthTightenerLeft", "MouthTightenerRight",
  "CheekPuffLeft", "CheekPuffRight",
  "MouthUpperLeft", "MouthUpperRight", "MouthLowerLeft", "MouthLowerRight",
  "LipFunnelUpper", "LipFunnelLower",
  "TongueOut",
  "MouthSmileL", "MouthSmileR", "MouthFrownL", "MouthFrownR", "MouthUpperUpL", "MouthUpperUpR",
];
const CURATED_MODEL_SET = new Set(CURATED_MODEL_TARGETS);
const STOCK_AGGREGATE_PARENTS = {CheekPuffLeft: "CheekPuff", CheekPuffRight: "CheekPuff", LipFunnelUpper: "MouthFunnel", LipFunnelLower: "MouthFunnel", MouthUpperLeft: "MouthLeft", MouthLowerLeft: "MouthLeft", MouthUpperRight: "MouthRight", MouthLowerRight: "MouthRight"};
const AGGREGATE_CHILDREN_MAP = {CheekPuff: ["CheekPuffLeft", "CheekPuffRight"], MouthFunnel: ["LipFunnelUpper", "LipFunnelLower"], MouthLeft: ["MouthUpperLeft", "MouthLowerLeft"], MouthRight: ["MouthUpperRight", "MouthLowerRight"]};
const DEFAULT_DIAG_CHANNELS = DIAGNOSTIC_GROUPS.flatMap(group => group.items.map(item => item.name));
const MORPH_META = new Map(DIAGNOSTIC_GROUPS.flatMap(group => group.items.map(item => [item.name, item])));
export const ROUTABLE_CHANNELS = MORPH_GROUPS.flatMap(group => group.items.map(item => item.name));
export const CURATED_STOCK_TARGETS = ROUTABLE_CHANNELS.filter(name => !CURATED_MODEL_SET.has(name));
const PURE_EXTENDED_SET = new Set(MORPH_GROUPS.flatMap(group => group.items.filter(item => item.tag === "missing").map(item => item.name)));
const PRESET_MODES = ["curated", "hybrid", "model_only"];
export const MOUTH_PRESETS = {
  curated: Object.fromEntries(ROUTABLE_CHANNELS.map(name => [name, CURATED_MODEL_SET.has(name) ? "model" : "stock"])),
  hybrid: Object.fromEntries(ROUTABLE_CHANNELS.map(name => [name, PURE_EXTENDED_SET.has(name) ? "model" : "stock"])),
  model_only: Object.fromEntries(ROUTABLE_CHANNELS.map(name => [name, "model"])),
};
export function matchingPreset(sources) {
  for (const mode of PRESET_MODES) {
    const target = MOUTH_PRESETS[mode];
    if (ROUTABLE_CHANNELS.every(name => sources?.[name] === target[name])) return mode;
  }
  return "custom";
}
export function resolveChannelSources(mouthMode = "curated", hybridChannels = null, channelSources = null) {
  const baseKey = PRESET_MODES.includes(mouthMode) ? mouthMode : "curated";
  const resolved = {...MOUTH_PRESETS[baseKey]};
  if (!channelSources && mouthMode === "hybrid" && Array.isArray(hybridChannels)) {
    const allowed = new Set(hybridChannels);
    for (const name of ROUTABLE_CHANNELS) {
      if (PURE_EXTENDED_SET.has(name)) continue;
      const stockKey = STOCK_AGGREGATE_PARENTS[name] ?? name;
      resolved[name] = allowed.has(stockKey) ? "stock" : "model";
    }
  }
  if (channelSources && typeof channelSources === "object") {
    for (const name of ROUTABLE_CHANNELS) {
      const value = channelSources[name];
      const valid = PURE_EXTENDED_SET.has(name) ? (value === "model" || value === "off") : (value === "stock" || value === "model" || value === "off");
      if (valid) resolved[name] = value;
    }
  }
  return resolved;
}
export const CURATED_CALIB_PRESET_ID = "curated_calib";
export const TONGUE_CALIB_PRESET_ID = "tongue_calib";
export const CHEEK_CALIB_PRESET_ID = "cheek_calib";
export const LIPS_CALIB_PRESET_ID = "lips_calib";
export const EXPR_CALIB_PRESET_ID = "expr_calib";
export const TONGUE_CALIB_FRAMES = 15;
const TONGUE_CALIB_STALL_MS = 10000;
const CALIB_STEP_META = {
  neutral: {title: {zh: "放松", en: "Relax"},
    instruction: {zh: "自然放松嘴部，舌头收在口内", en: "Relax your mouth naturally with your tongue inside"}},
  JawOpen: {skippable: true, title: {zh: "自然张嘴", en: "Jaw open"},
    instruction: {zh: "自然张开下颌，舌头留在口内", en: "Open your jaw naturally, tongue inside your mouth"}},
  TongueOut: {skippable: true, title: {zh: "伸舌", en: "Tongue out"},
    instruction: {zh: "舌头直向前伸到舒适长度", en: "Extend your tongue straight forward to a comfortable length"}},
  TongueLeft: {skippable: true, title: {zh: "舌向左", en: "Tongue left"},
    instruction: {zh: "舌头向自身左侧伸出", en: "Extend your tongue to your own left"}},
  TongueRight: {skippable: true, title: {zh: "舌向右", en: "Tongue right"},
    instruction: {zh: "舌头向自身右侧伸出", en: "Extend your tongue to your own right"}},
  TongueUp: {skippable: true, title: {zh: "舌向上", en: "Tongue up"},
    instruction: {zh: "整条舌头朝上伸出，不只是弯起舌尖", en: "Extend your whole tongue upward, not just the tip"}},
  TongueDown: {skippable: true, title: {zh: "舌向下", en: "Tongue down"},
    instruction: {zh: "舌头朝下伸出", en: "Extend your tongue downward"}},
  TongueRoll: {skippable: true, title: {zh: "卷舌", en: "Tongue roll"},
    instruction: {zh: "舌头两侧向上卷成筒形，不只是舌尖上弯；做不到可以跳过", en: "Roll the sides of your tongue into a tube, not just the tip; skip if you cannot"}},
  CheekPuffLeft: {skippable: true, title: {zh: "左鼓腮", en: "Left cheek puff"},
    instruction: {zh: "只鼓起左侧面颊，右侧保持放松", en: "Puff only your left cheek while keeping the right side relaxed"}},
  CheekPuffRight: {skippable: true, title: {zh: "右鼓腮", en: "Right cheek puff"},
    instruction: {zh: "只鼓起右侧面颊，左侧保持放松", en: "Puff only your right cheek while keeping the left side relaxed"}},
  CheekSuckLeft: {skippable: true, title: {zh: "左吸腮", en: "Left cheek suck"},
    instruction: {zh: "只向内吸左侧面颊，右侧保持放松", en: "Suck only your left cheek inward while keeping the right side relaxed"}},
  CheekSuckRight: {skippable: true, title: {zh: "右吸腮", en: "Right cheek suck"},
    instruction: {zh: "只向内吸右侧面颊，左侧保持放松", en: "Suck only your right cheek inward while keeping the left side relaxed"}},
  MouthTightenerLeft: {skippable: true, title: {zh: "左嘴角拉紧", en: "Left mouth tightener"},
    instruction: {zh: "左嘴角水平收紧，区别于压唇或微笑", en: "Tighten your left mouth corner horizontally, distinct from pressing or smiling"}},
  MouthTightenerRight: {skippable: true, title: {zh: "右嘴角拉紧", en: "Right mouth tightener"},
    instruction: {zh: "右嘴角水平收紧，区别于压唇或微笑", en: "Tighten your right mouth corner horizontally, distinct from pressing or smiling"}},
  MouthUpperLeft: {skippable: true, title: {zh: "上唇左移", en: "Upper lip left"},
    instruction: {zh: "只让上唇向自身左侧横移，下唇放松", en: "Move only your upper lip to your own left; relax the lower lip"}},
  MouthUpperRight: {skippable: true, title: {zh: "上唇右移", en: "Upper lip right"},
    instruction: {zh: "只让上唇向自身右侧横移，下唇放松", en: "Move only your upper lip to your own right; relax the lower lip"}},
  MouthLowerLeft: {skippable: true, title: {zh: "下唇左移", en: "Lower lip left"},
    instruction: {zh: "只让下唇向自身左侧横移，尽量不移动下颌", en: "Move only your lower lip to your own left without moving your jaw"}},
  MouthLowerRight: {skippable: true, title: {zh: "下唇右移", en: "Lower lip right"},
    instruction: {zh: "只让下唇向自身右侧横移，尽量不移动下颌", en: "Move only your lower lip to your own right without moving your jaw"}},
  LipFunnelUpper: {skippable: true, title: {zh: "上唇漏斗", en: "Upper lip funnel"},
    instruction: {zh: "只把上唇向外翻成漏斗，下唇放松", en: "Turn only your upper lip outward into a funnel, lower lip relaxed"}},
  LipFunnelLower: {skippable: true, title: {zh: "下唇漏斗", en: "Lower lip funnel"},
    instruction: {zh: "只把下唇向外翻成漏斗，上唇放松", en: "Turn only your lower lip outward into a funnel, upper lip relaxed"}},
  MouthSmileL: {skippable: true, title: {zh: "左微笑", en: "Left smile"},
    instruction: {zh: "只向上拉起左嘴角微笑，右侧保持放松", en: "Raise only your left mouth corner into a smile"}},
  MouthSmileR: {skippable: true, title: {zh: "右微笑", en: "Right smile"},
    instruction: {zh: "只向上拉起右嘴角微笑，左侧保持放松", en: "Raise only your right mouth corner into a smile"}},
  MouthFrownL: {skippable: true, title: {zh: "左撇嘴", en: "Left frown"},
    instruction: {zh: "只把左嘴角向下压", en: "Lower only your left mouth corner"}},
  MouthFrownR: {skippable: true, title: {zh: "右撇嘴", en: "Right frown"},
    instruction: {zh: "只把右嘴角向下压", en: "Lower only your right mouth corner"}},
  MouthUpperUpL: {skippable: true, title: {zh: "左上唇上抬", en: "Left upper lip up"},
    instruction: {zh: "只向上抬起左半上唇，露出左侧上齿", en: "Raise only the left half of your upper lip"}},
  MouthUpperUpR: {skippable: true, title: {zh: "右上唇上抬", en: "Right upper lip up"},
    instruction: {zh: "只向上抬起右半上唇，露出右侧上齿", en: "Raise only the right half of your upper lip"}},
};
const CALIB_PRESET_DEFS = [
  {
    id: CURATED_CALIB_PRESET_ID, planId: "curated_all", groupId: null,
    nameKey: "calibCuratedPresetName", descKey: "calibCuratedPresetDesc",
    stepIds: [
      "neutral", "JawOpen",
      "TongueOut", "TongueLeft", "TongueRight", "TongueUp", "TongueDown", "TongueRoll",
      "CheekPuffLeft", "CheekPuffRight", "CheekSuckLeft", "CheekSuckRight", "MouthTightenerLeft", "MouthTightenerRight",
      "MouthUpperLeft", "MouthUpperRight", "MouthLowerLeft", "MouthLowerRight", "LipFunnelUpper", "LipFunnelLower",
      "MouthSmileL", "MouthSmileR", "MouthFrownL", "MouthFrownR", "MouthUpperUpL", "MouthUpperUpR",
    ],
  },
  {
    id: TONGUE_CALIB_PRESET_ID, planId: "tongue", groupId: "tongue",
    nameKey: "calibPresetName", descKey: "calibPresetDesc",
    stepIds: ["neutral", "JawOpen", "TongueOut", "TongueLeft", "TongueRight", "TongueUp", "TongueDown", "TongueRoll"],
  },
  {
    id: CHEEK_CALIB_PRESET_ID, planId: "cheek_corner", groupId: "cheek_corner",
    nameKey: "calibCheekPresetName", descKey: "calibCheekPresetDesc",
    stepIds: ["neutral", "JawOpen", "CheekPuffLeft", "CheekPuffRight", "CheekSuckLeft", "CheekSuckRight", "MouthTightenerLeft", "MouthTightenerRight"],
  },
  {
    id: LIPS_CALIB_PRESET_ID, planId: "lips_split", groupId: "lips_split",
    nameKey: "calibLipsPresetName", descKey: "calibLipsPresetDesc",
    stepIds: ["neutral", "JawOpen", "MouthUpperLeft", "MouthUpperRight", "MouthLowerLeft", "MouthLowerRight", "LipFunnelUpper", "LipFunnelLower"],
  },
  {
    id: EXPR_CALIB_PRESET_ID, planId: "mouth_expr", groupId: "mouth_expr",
    nameKey: "calibExprPresetName", descKey: "calibExprPresetDesc",
    stepIds: ["neutral", "JawOpen", "MouthSmileL", "MouthSmileR", "MouthFrownL", "MouthFrownR", "MouthUpperUpL", "MouthUpperUpR"],
  },
];
const CALIB_PRESET_MAP = new Map(CALIB_PRESET_DEFS.map(def => [def.id, def]));
function buildCalibPreset(def) {
  return {
    id: def.id,
    planId: def.planId,
    groupId: def.groupId,
    name: {zh: messages["zh-CN"][def.nameKey], en: messages.en[def.nameKey]},
    description: {zh: messages["zh-CN"][def.descKey], en: messages.en[def.descKey]},
    steps: def.stepIds.map(id => ({id, demo_id: id, ...CALIB_STEP_META[id]})),
  };
}
function allCalibPresets() {
  return CALIB_PRESET_DEFS.map(buildCalibPreset);
}
export const PAGES = ["tracking", "recording", "training", "diagnostics", "preferences"];
const PAGE_NAV = {tracking: "workspace", recording: "recording", training: "training", diagnostics: "diagnostics", preferences: "advanced"};
export function routePage(hash = "") { const page = hash.replace(/^#\/?/, ""); return PAGES.includes(page) ? page : "tracking"; }
const LABELS = {title: "title", "host-label": "host", "model-label": "model", "model-help": "modelHelp", start: "start", "preview-open": "previewOpen", capture: "capture", stop: "stop",
  "camera-mouth-option": "cameraMouth", "camera-left-option": "cameraLeft", "camera-right-option": "cameraRight",
  "advanced-title": "advanced", "diagnostics-title": "diagnostics", "port-label": "port", "eye-left-port-label": "eyeLeftPort", "eye-right-port-label": "eyeRightPort", "device-label": "device", "expiry-label": "expiry", "expiry-help": "expiryHelp", "fps-label": "fps",
  "filtering-title": "filteringTitle", "filtering-help": "filteringHelp", "filter-enabled-label": "filterEnabled",
  "filter-min-cutoff-label": "filterMinCutoff", "filter-min-cutoff-help": "filterMinCutoffHelp",
  "filter-beta-label": "filterBeta", "filter-beta-help": "filterBetaHelp",
  "filter-d-cutoff-label": "filterDCutoff", "filter-d-cutoff-help": "filterDCutoffHelp",
  "inference-settings-title": "inferenceSettingsTitle", "inference-settings-help": "inferenceSettingsHelp", "connection-settings-help": "connectionSettingsHelp",
  "inference-fps-label": "inferenceFpsLabel", "inference-fps-help": "inferenceFpsHelp",
  "gpu-device-label": "gpuDeviceLabel", "gpu-device-help": "gpuDeviceHelp",
  "cpu-threads-label": "cpuThreadsLabel", "cpu-threads-help": "cpuThreadsHelp", "cpu-threads-auto": "cpuThreadsAuto",
  "udp-label": "udp", "output-port-label": "outputPort", "settings-help": "settingsHelp", save: "save", replay: "replay", "replay-path-label": "replayPath",
  "preview-label": "preview", "all-channels-title": "allChannels", "unknown-help": "unknownHelp", migration: "migration",
  "recording-title": "recordingTitle", "record-help": "recordHelp", "person-label": "person", "guided-label": "guided", "voice-label": "voice", "consent-label": "consent",
  "record-start": "recordStart", "record-stop": "recordStop", "record-cancel": "cancel", "training-title": "trainingTitle", "training-help": "trainingHelp",
  "guide-ready": "guideReady", "guide-finish": "guideFinish", "guide-confirm": "guideConfirm", "guide-skip": "guideSkip",
  "guide-prev": "guidePrevStep", "guide-next": "guideNextStep", "guide-select-label": "guideSelect",
  "guide-mode-label": "guideMode", "guide-auto-option": "guideAuto", "guide-manual-option": "guideManual",
  "guide-prepare-label": "guidePrepareSeconds", "record-continue": "guideContinue",
  "label-stage-label": "labelStage", "raw-only-option": "rawOnly", "instant-option": "instantLabels",
  "receive-results-label": "receiveResults", "receive-results-hint": "receiveResultsHint",
  "review-title": "reviewTitle", "review-help": "reviewHelp", "review-all-label": "reviewAll", "review-load": "reviewLoad", "review-prev": "previous", "review-next": "next", "review-select-page": "selectPage",
  "review-proposal": "reviewProposal", "review-targets-label": "reviewTargets", "reviewer-label": "reviewer", "observation-label": "observation", "visible-option": "visible", "uncertain-option": "uncertain", "occluded-option": "occluded", "no-mouth-option": "noMouth", "review-consent-label": "reviewConsent", "review-apply": "reviewApply",
  "train-action-label": "trainAction", "train-start": "trainStart", "train-cancel": "cancel", "engine-label": "engine", "providers-label": "providers",
  "fallback-label": "fallback", "source-label": "source", "result-label": "result", "source-age-label": "sourceAge", "receive-age-label": "receiveAge",
  "rate-label": "rates", "drop-label": "drops", "queue-label": "queue", "inference-label": "inference", "latency-label": "latency", "stock-label": "stock",
  "reference-title": "referenceTitle", "reference-select-label": "referenceSelect", "reference-prev": "previousPose", "reference-next": "nextPose",
  "reference-neutral-caption": "referenceNeutral", "reference-target-caption": "referenceTarget", "reference-profile-caption": "referenceProfile",
  "reference-directions": "referenceDirections", "reference-details-title": "referenceDetails", "reference-license": "referenceLicense",
  "nav-caption": "navCaption", "nav-live-label": "navLive", "nav-record-label": "navRecord", "nav-train-label": "navTrain", "nav-diagnostics-label": "navDiagnostics", "nav-settings-label": "navSettings",
  "local-label": "localLabel", "privacy-note": "privacyNote", "workspace-caption": "workspaceCaption", "page-eyebrow": "pageEyebrow", "page-intro": "pageIntro",
  "headset-title": "headsetTitle", "headset-select-label": "headsetSelect", "model-path-label": "modelPath", "run-help": "runHelp", "go-diagnostics": "goDiagnostics",
  "settings-diag-text": "settingsDiagText", "settings-go-diagnostics": "settingsGoDiagnostics",
  "diag-tab-expressions-label": "diagTabExpressions", "diag-tab-connection-label": "diagTabConnection",
  "expr-active-only": "exprActiveOnly", "expr-compare-toggle": "exprCompareToggle", "expr-src-all": "exprSrcAll", "expr-src-native": "exprSrcNative", "expr-src-model": "exprSrcModel", "expr-empty": "exprEmptyFilter",
  "expr-pins-clear": "exprPinsClear", "expr-pins-reset": "exprPinsReset", "expr-pins-empty": "exprPinsEmpty",
  "conn-card-rates-title": "connCardRates", "conn-card-engine-title": "connCardEngine", "conn-card-stream-title": "connCardStream", "conn-card-session-title": "connCardSession", "live-stock-label": "liveStock",
  "camera-eyebrow": "cameraEyebrow", "camera-title": "cameraTitle", "camera-empty-help": "cameraEmptyHelp", "camera-privacy": "cameraPrivacy",
  "output-eyebrow": "outputEyebrow", "output-title": "outputTitle", "output-note": "outputNote", "footer-note": "footerNote",
  "capture-stop": "closeCamera", "first-model-text": "firstModelText", "go-capture": "goCapture",
  "reference-picker-title": "referencePicker", "record-options-title": "recordOptions", "replay-tools-title": "replayTools",
  "train-go-record": "goCapture", "train-go-review": "goReview",
  "train-step-one": "trainStepOne", "train-step-one-help": "trainStepOneHelp", "train-step-two": "trainStepTwo", "train-step-two-help": "trainStepTwoHelp",
  "train-step-three": "trainStepThree", "train-step-three-help": "trainStepThreeHelp", "training-tools-title": "trainingTools", "training-tools-help": "trainingToolsHelp", "technical-error-title": "technicalError",
  "cymple-relay-eyebrow": "cympleRelayEyebrow", "cymple-relay-title": "cympleRelayTitle", "cymple-relay-help": "cympleRelayHelp",
  "cymple-relay-start": "cympleRelayStart", "cymple-relay-stop": "cympleRelayStop", "cymple-left-title": "cympleLeftEye", "cymple-right-title": "cympleRightEye",
  "cymple-relay-options-title": "cympleRelayOptions", "cymple-host-label": "cympleHost", "cymple-port-label": "cymplePort",
  "cymple-left-port-label": "cympleLeftPort", "cymple-right-port-label": "cympleRightPort",
  "cymple-left-orient-title": "cympleLeftEye", "cymple-right-orient-title": "cympleRightEye",
  "cymple-left-rotate-label": "cympleRotate", "cymple-right-rotate-label": "cympleRotate",
  "cymple-left-hflip-label": "cympleHflip", "cymple-right-hflip-label": "cympleHflip",
  "cymple-left-vflip-label": "cympleVflip", "cymple-right-vflip-label": "cympleVflip",
  "mouth-mode-label": "mouthMode", "mouth-mode-help": "mouthModeHelp",
  "preset-curated-title": "presetCuratedTitle", "preset-curated-desc": "presetCuratedDesc",
  "preset-hybrid-title": "presetHybridTitle", "preset-hybrid-desc": "presetHybridDesc",
  "preset-model-title": "presetModelTitle", "preset-model-desc": "presetModelDesc",
  "hybrid-channels-title": "hybridChannelsTitle", "hybrid-channels-help": "hybridChannelsHelp",
  "filter-all": "filterAll", "filter-stock": "filterStock", "filter-model": "filterModel", "filter-limited": "filterLimited",
  "model-mirror-summary": "modelMirrorSummary", "model-mirror-hint": "modelMirrorHint", "dinov3-license": "dinov3License",
  "device-auto": "deviceAuto", "device-dml": "deviceDml", "device-cpu": "deviceCpu", "device-cuda": "deviceCuda", "device-openvino": "deviceOpenvino",
  "discard-settings": "discardSettings", "calib-reset": "headReset", "calib-reset-group": "headResetGroup",
  "lora-guide": "loraGuide", "lora-eyebrow": "loraEyebrow", "lora-title": "loraTitle", "lora-intro": "loraIntro",
  "lora-step1-title": "loraStep1Title", "lora-step2-title": "loraStep2Title",
  "lora-mode-tongue6-title": "loraModeTongueTitle", "lora-mode-tongue6-desc": "loraModeTongueDesc",
  "lora-mode-curated24-title": "loraModeCuratedTitle", "lora-mode-curated24-desc": "loraModeCuratedDesc",
  "lora-mode-all50-title": "loraModeAll50Title", "lora-mode-all50-desc": "loraModeAll50Desc",
  "lora-session-label": "loraSessionLabel", "lora-go-record": "loraGoRecord", "lora-refresh": "loraRefresh",
  "lora-backend-label": "loraBackendLabel", "lora-backend-auto": "loraBackendAuto", "lora-backend-wgpu": "loraBackendWgpu", "lora-backend-cpu": "loraBackendCpu",
  "lora-start": "loraStart", "lora-cancel": "cancel", "lora-restore-base": "loraRestoreBase", "lora-apply-latest": "loraApplyLatest", "lora-models-title": "loraModelsTitle",
  "lora-go-tracking": "loraGoTracking", "lora-return-train": "loraReturnTrain", "lora-match-scope": "loraMatchScope",
  "lora-switch-go-tracking": "loraSwitchGoTracking", "lora-switch-go-diag": "loraSwitchGoDiag", "lora-error-diag": "loraErrorDiag",
  "lora-capture-done-text": "loraCaptureDoneText", "lora-progress-tray-hint": "loraProgressTrayHint", "lora-live-notice": "loraLiveNotice",
  "quit-service": "quitService", "update-dismiss": "updateDismiss"};
const MOVING_STEPS = new Set(["tongue_sweep", "negative_pucker_release", "negative_speech"]);
const display = x => x == null || x === "" ? "—" : String(x);
const fixed = (x, n = 1) => x != null && Number.isFinite(Number(x)) ? Number(x).toFixed(n) : "—";
const percentile = x => x ? `${fixed(x.p50)} / ${fixed(x.p95)} ms` : "—";
function jsonResponse(data, status = 200) {
  const payload = data === undefined ? "" : JSON.stringify(data);
  return {
    ok: status >= 200 && status < 300,
    status,
    async text() { return payload; },
    async json() { return payload ? JSON.parse(payload) : null; },
  };
}
function invokeWithSignal(tauriCore, command, args, signal) {
  if (signal?.aborted) {
    const err = new Error("Aborted");
    err.name = "AbortError";
    return Promise.reject(err);
  }
  const promise = args === undefined ? tauriCore.invoke(command) : tauriCore.invoke(command, args);
  if (!signal) return promise;
  return new Promise((resolve, reject) => {
    const onAbort = () => {
      const err = new Error("Aborted");
      err.name = "AbortError";
      reject(err);
    };
    signal.addEventListener("abort", onAbort, {once: true});
    Promise.resolve(promise).then(
      value => { signal.removeEventListener("abort", onAbort); resolve(value); },
      error => { signal.removeEventListener("abort", onAbort); reject(error); },
    );
  });
}
function toBytes(raw) {
  if (raw instanceof Uint8Array) return raw;
  if (raw instanceof ArrayBuffer) return new Uint8Array(raw);
  if (ArrayBuffer.isView(raw)) return new Uint8Array(raw.buffer, raw.byteOffset, raw.byteLength);
  if (Array.isArray(raw)) return new Uint8Array(raw);
  return new Uint8Array(0);
}
export function createTauriFetcher(tauriCore, fallbackFetch = null) {
  if (!tauriCore || typeof tauriCore.invoke !== "function") {
    throw new TypeError("tauriCore.invoke is required");
  }
  return async function tauriFetch(path, opts = {}) {
    const method = String(opts.method || "GET").toUpperCase();
    const url = new URL(path, "http://tauri.local");
    const pathname = url.pathname;
    const params = url.searchParams;
    const parseBody = () => {
      if (opts.body == null || opts.body === "") return {};
      return typeof opts.body === "string" ? JSON.parse(opts.body) : opts.body;
    };
    const run = async (command, args) => {
      try {
        const result = await invokeWithSignal(tauriCore, command, args, opts.signal);
        return jsonResponse(result, 200);
      } catch (err) {
        if (err?.name === "AbortError") throw err;
        return {
          ok: false,
          status: 400,
          async text() { return JSON.stringify({error: String(err)}); },
          async json() { return {error: String(err)}; },
        };
      }
    };
    const runJpeg = async (command, args, emptyStatus) => {
      try {
        const bytes = toBytes(await invokeWithSignal(tauriCore, command, args, opts.signal));
        if (bytes.byteLength === 0) {
          return {
            ok: emptyStatus >= 200 && emptyStatus < 300,
            status: emptyStatus,
            async blob() { return new Blob([], {type: "image/jpeg"}); },
            async text() { return ""; },
          };
        }
        return {
          ok: true,
          status: 200,
          async blob() { return new Blob([bytes], {type: "image/jpeg"}); },
          async text() { return ""; },
        };
      } catch (err) {
        if (err?.name === "AbortError") throw err;
        return {
          ok: false,
          status: 400,
          async text() { return JSON.stringify({error: String(err)}); },
        };
      }
    };

    if (method === "GET" && pathname === "/api/status") return run("get_status");
    if (method === "GET" && pathname === "/api/expressions") return run("get_expressions");
    if (method === "GET" && pathname === "/api/config") return run("get_config");
    if (method === "GET" && pathname === "/api/gpu-adapters") return run("list_gpu_adapters");
    if (method === "GET" && pathname === "/api/presets") return run("get_presets");
    if (method === "GET" && pathname === "/api/discovery") {
      const rawHost = params.get("host");
      const rawPort = params.get("port");
      if (rawHost == null && rawPort == null) return run("discover_sources");
      const host = rawHost && rawHost.trim() ? rawHost.trim() : null;
      const parsedPort = rawPort != null && rawPort.trim() !== "" ? Number(rawPort) : null;
      const port = Number.isInteger(parsedPort) ? parsedPort : null;
      return run("discover_sources", {host, port});
    }
    if (method === "GET" && pathname === "/api/update-check") {
      const rawForce = params.get("force");
      const force = rawForce === "1" || rawForce === "true";
      return run("check_updates", {force});
    }
    if (method === "GET" && pathname === "/api/preview.jpg") return runJpeg("get_preview_frame", undefined, 204);
    if (method === "GET" && pathname === "/api/recording/review") {
      const rawOffset = params.get("offset");
      const rawLimit = params.get("limit");
      const rawAll = params.get("all");
      const offset = rawOffset != null && rawOffset !== "" && Number.isFinite(Number(rawOffset)) ? Math.max(0, Math.trunc(Number(rawOffset))) : 0;
      const limit = rawLimit != null && rawLimit !== "" && Number.isFinite(Number(rawLimit)) ? Math.max(1, Math.trunc(Number(rawLimit))) : 24;
      const all = rawAll === "true" || rawAll === "1";
      return run("get_review_samples", {offset, limit, all});
    }
    if (method === "GET" && pathname === "/api/recording/image") {
      const session = params.get("session") ?? "";
      const sample = params.get("sample") ?? "";
      return runJpeg("get_review_image", {session, sample}, 404);
    }
    if (method === "POST" && pathname === "/api/model/default") return run("download_default",parseBody());
    if (method === "POST" && pathname === "/api/model/head") return run("feature_head",parseBody());
    if (method === "POST" && pathname === "/api/model/head-v2") return run("feature_head_v2",parseBody());
    if (method === "POST" && pathname === "/api/model/select") {
      const body = parseBody();
      return run("select_model", {initial: typeof body.initial === "string" ? body.initial : ""});
    }
    if (method === "POST" && pathname === "/api/config") return run("set_config", {changes: parseBody()});
    if (method === "POST" && pathname === "/api/start") return run("start_runtime", {payload: parseBody()});
    if (method === "POST" && pathname === "/api/prepare") return run("prepare_model");
    if (method === "POST" && pathname === "/api/personalization") return run("personalization_action", {payload: parseBody()});
    if (method === "POST" && pathname === "/api/recording") return run("recording_action", {payload: parseBody()});
    if (method === "POST" && pathname === "/api/recording/display") return run("recording_display", {payload: parseBody()});
    if (method === "POST" && pathname === "/api/recording/review") return run("recording_review", {payload: parseBody()});
    if (method === "POST" && pathname === "/api/training") return run("training_action", {payload: parseBody()});
    if (method === "POST" && pathname === "/api/personal-lora") return run("personal_lora_action", {payload: parseBody()});
    if (method === "POST" && pathname === "/api/cymple-relay") return run("cymple_relay_action", {payload: parseBody()});
    if (method === "POST" && pathname === "/api/stop") return run("stop_runtime");
    if (method === "POST" && pathname === "/api/shutdown") return run("quit_app");
    if (!pathname.startsWith("/api/") && typeof fallbackFetch === "function") return fallbackFetch(path, opts);
    return {
      ok: false,
      status: 404,
      async text() { return JSON.stringify({error: `Unknown route: ${method} ${pathname}`}); },
    };
  };
}
export async function requestJson(fetcher, path, body, timeoutMs = 3500) {
  const method = body === undefined ? "GET" : "POST", controller = new AbortController();
  const timeout = setTimeout(() => controller.abort(), timeoutMs);
  try {
    const response = await fetcher(path, {method, cache: "no-store", signal: controller.signal,
      ...(body === undefined ? {} : {headers: {"Content-Type": "application/json"}, body: JSON.stringify(body)})});
    const text = await response.text(); let data;
    try { data = text ? JSON.parse(text) : null; } catch { throw Error(`${method} ${path} · HTTP ${response.status}: ${text.slice(0, 240)}`); }
    if (!response.ok) throw Error(`${method} ${path} · HTTP ${response.status}: ${data?.error || text}`);
    return data;
  } catch (error) { if (error.name === "AbortError") throw Error(`${method} ${path}: request timed out (${timeoutMs} ms)`); throw error; }
  finally { clearTimeout(timeout); }
}
export function deriveView(status, online, ageMs = 0) {
  const running = status?.running === true, current = online && ageMs < 4000;
  const connection = status?.connected === true || running && status?.source_mode === "replay";
  const video = current && running && connection && status?.metrics?.video_fresh === true;
  const valid = video && status?.prediction?.fresh === true && status?.prediction?.state === "valid" && status?.metrics?.source_fresh === true;
  return {running, current, video, valid, key: !current ? "offline" : !running ? "stopped" : !connection ? "connecting" :
    status?.capture_only ? "recordingOnly" : valid ? "running" : "stale"};
}
export function channelValue(status, name, valid) {
  if (!valid || (!status?.model?.trained_channels?.includes(name) && !status?.prediction?.native_channels?.includes(name))) return null;
  const i = status.contract?.channels?.indexOf(name) ?? -1;
  if (i < 0 || !(BigInt(status.prediction.valid_mask ?? 0) & (1n << BigInt(i)))) return null;
  const value = status.prediction.channels?.[name];
  return Number.isFinite(value) && value >= 0 && value <= 1 ? value : null;
}
export function stockChannelValue(status, name, valid) {
  if (!valid) return null;
  const stockMap = status?.prediction?.stock_channels;
  if (stockMap && Object.hasOwn(stockMap, name)) {
    const value = stockMap[name];
    return Number.isFinite(value) && value >= 0 && value <= 1 ? value : null;
  }
  if (status?.prediction?.native_channels?.includes(name)) return channelValue(status, name, valid);
  return null;
}
export function modelChannelValue(status, name, valid) {
  if (!valid || !status?.model?.trained_channels?.includes(name)) return null;
  const modelMap = status?.prediction?.model_channels;
  if (modelMap) {
    const i = status.contract?.channels?.indexOf(name) ?? -1;
    if (i >= 0 && status.prediction.model_valid_mask != null &&
        !(BigInt(status.prediction.model_valid_mask) & (1n << BigInt(i)))) return null;
    const value = modelMap[name];
    return Number.isFinite(value) && value >= 0 && value <= 1 ? value : null;
  }
  if (!status?.prediction?.native_channels?.includes(name)) return channelValue(status, name, valid);
  return null;
}
export function captureProgress(status, preset, preview = false) {
  const external = status?.external_guide, recording = status?.recording;
  const active = external?.running === true || ["recording","collecting"].includes(recording?.state);
  const guide = !preview && (external && preset?.id === external.case ? external :
    recording?.guide && (active || recording.guide.preset_id === preset?.id) ? recording.guide : null);
  if (active && !guide) return {total:0,current:0,active,phaseKey:"captureFree"};
  const total = guide?.steps?.length ?? guide?.total ?? preset?.steps?.length ?? 0;
  const phase = guide?.phase ?? "practice", done = ["done","finished"].includes(phase);
  const current = total && guide && phase !== "practice" ? done ? total : Math.min((guide.index ?? 0)+1,total) : 0;
  const phaseKey = !guide ? "captureIdle" : guide.paused || recording?.state === "cancelled" ? "capturePaused" :
    !active && !external && !done ? "capturePaused" :
    ({prepare:"capturePrepare",hold:"captureHold",review:"captureReview",finished:"visualdone"})[phase] ?? "visual"+phase;
  return {total,current,active,phaseKey};
}
export function initialPinnedChannels(storage) {
  let raw = null;
  try { raw = storage?.getItem(PINNED_CHANNELS_KEY); } catch {}
  if (raw == null) return [...PRIMARY_CHANNELS];
  try {
    const parsed = JSON.parse(raw);
    if (Array.isArray(parsed)) return [...new Set(parsed.filter(name => typeof name === "string" && name.trim()))];
  } catch {}
  return [...PRIMARY_CHANNELS];
}
export function createApp(doc, options = {}) {
  const fetcher = options.fetch ?? globalThis.fetch.bind(globalThis), timers = options.timers ?? globalThis;
  const now = options.now ?? Date.now, urls = options.urlApi ?? globalThis.URL, storage = options.storage;
  const speech = options.speech ?? globalThis.speechSynthesis, Utterance = options.Utterance ?? globalThis.SpeechSynthesisUtterance;
  const navigation = options.navigation, tauriCore = options.tauriCore;
  function syncTrayLanguage(language) {
    try {
      const p = tauriCore?.invoke?.("set_tray_language", {language});
      if (p && typeof p.catch === "function") p.catch(() => {});
    } catch {}
  }
  function isSafeExternalUrl(href) {
    if (typeof href !== "string") return false;
    const trimmed = href.trim();
    if (!/^https:\/\//i.test(trimmed) || trimmed.length <= 8 || trimmed[8] === "/") return false;
    if (/[\u0000-\u001f\u007f\s"\\]/.test(trimmed)) return false;
    return true;
  }
  function wireExternalLink(link, href) {
    if (!tauriCore?.invoke || !isSafeExternalUrl(href)) return;
    const open = event => {
      event?.preventDefault?.();
      try {
        const p = tauriCore.invoke("open_external_url", {url: href});
        if (p && typeof p.catch === "function") p.catch(() => {});
      } catch {}
    };
    link.addEventListener("click", open);
    link.addEventListener("auxclick", event => {
      if (event?.button === 1) open(event);
    });
  }
  const get = id => doc.getElementById(id), state = {language: initialLanguage(storage, options.languages ?? []), config: null, status: null,
    online: false, at: 0, guideAt: 0, busy: "", dirty: false, error: "", errorKey: "", polling: false, pollError: "", destroyed: false, stoppedByUser: false, generation: 0,
    previewGeneration: 0, previewBusy: false, previewAbort: null, previewUrl: null, previewError: false, previewOwner: null, spoken: null,
    reviews: null, reviewFocus: null, reviewSelected: new Set(), reviewThumbUrls: new Map(), reviewFocusUrl: null, reviewGeneration: 0, reviewFocusGeneration: 0,
    reference: null, referenceLoading: true, referenceSelected: "neutral",
    referenceKey: "", referencePose: null, referenceAnimated: false, referenceImageError: false,
    discovering: false, discovered: [], discoveryError: "", discoveryDone: false, discoveryKey: "", pickingModel: false,
    page: routePage(navigation?.location.hash), cameraPage: "", referencePaintedKey: "", visualReporting: false,
    presets: [], selectedPreset: null, presetPreview: false, presetOptionsKey: "", presetListKey: "", externalCase: null,
    startStep: 0, archiveKey: "", draftCamera: null, relayDirty: false, relayLeftManual: false, relayRightManual: false, relayLeftAuto: false, relayRightAuto: false, relayError: "", relayErrorKey: "",
    channelSources: {...MOUTH_PRESETS.curated}, channelFilter: "all", channelQuery: "",
    diagView: "expressions", exprRegion: "all", exprActiveOnly: false, exprCompare: true, exprSourceFilter: "all", exprQuery: "", exprFrozen: false, frozenSnapshot: null,
    pinnedChannels: initialPinnedChannels(storage), exprPolling: false, exprEndpointMissing: false,
    calib: {
      active: false, starting: false, paused: false, phase: "idle",
      presetId: CURATED_CALIB_PRESET_ID,
      index: 0, maxIndex: 0, collected: 0, prepareTotalMs: 3000, prepareRemainingMs: 0,
      automatic: true, error: "", errorKey: "", messageKey: "", runId: 0,
      timer: null, pollInFlight: false, actionInFlight: false, lastFrameAt: 0, lastCount: 0,
    },
    lora: {
      mode: "curated24", backend: "auto", sessionPath: "",
      error: "", switchMsgKey: "", switchTargetPath: "", sessionsKey: "", modelsKey: "", busyAction: "",
      pendingSessionId: "", refreshPending: false, refreshSeq: 0, catalogReqSeq: 0, catalogAppliedSeq: 0, selectingBaseFromTrain: false,
      stoppedLiveNotice: false, savedRecordOptions: null,
    },
    gpuAdaptersKey: "",
    calibPrepareSeconds: 3, loraPrepareSeconds: 3, recordPrepareSeconds: 7, headMessageKey: "", downloadingDefault: false, defaultModelPath: "",
    updateInfo: null, checkingUpdate: false, updateManual: false, updateDismissed: false, updateKey: ""};
  const isCalibPreset = (id = state.selectedPreset) => CALIB_PRESET_MAP.has(id);
  const isLoraPreset = (id = state.selectedPreset) => typeof id === "string" && id.startsWith("lora_");
  const currentCalibPreset = (id = state.calib.active || state.calib.starting ? state.calib.presetId : state.selectedPreset) => {
    const def = CALIB_PRESET_MAP.get(id) ?? CALIB_PRESET_DEFS[0];
    return buildCalibPreset(def);
  };
  const headV2Request = (action, target = null) => requestJson(fetcher, "/api/model/head-v2", target == null ? {action} : {action, target});
  const t = key => messages[state.language][key] ?? key, view = () => deriveView(state.status, state.online, now()-state.at);
  const choiceLabel = value => messages[state.language][`choice-${value}`] ?? value;
  const fieldLabel = name => t(name === "device" ? "trainDevice" : name === "split" ? "splitPath" : name);
  const rows = new Map(), trainInputs = new Map(), morphControls = new Map(), morphGroups = [], exprGroups = [], exprRegionBtns = new Map(); let rowKey = "", pinnedKey = "", specKey = "";
  function makeMorphControls() {
    if (morphControls.size) return;
    const list = get("hybrid-channels-list");
    for (const group of MORPH_GROUPS) {
      const section = doc.createElement("div");
      section.setAttribute("class", "morph-group");
      const head = doc.createElement("div");
      head.setAttribute("class", "morph-group-head");
      const titleWrap = doc.createElement("div");
      titleWrap.setAttribute("class", "morph-group-title-wrap");
      const titleEl = doc.createElement("strong");
      const countEl = doc.createElement("span");
      countEl.setAttribute("class", "morph-group-count");
      titleWrap.append(titleEl, countEl);
      const groupActions = doc.createElement("div");
      groupActions.setAttribute("class", "actions morph-group-actions");
      const stockCapableItems = group.items.filter(item => item.tag !== "missing");
      let allStockBtn = null;
      if (stockCapableItems.length) {
        allStockBtn = doc.createElement("button");
        allStockBtn.type = "button";
        allStockBtn.addEventListener("click", () => {
          for (const item of stockCapableItems) state.channelSources[item.name] = "stock";
          state.dirty = true; state.errorKey = ""; render();
        });
        groupActions.append(allStockBtn);
      }
      const allModelBtn = doc.createElement("button");
      allModelBtn.type = "button";
      allModelBtn.addEventListener("click", () => {
        for (const item of group.items) state.channelSources[item.name] = "model";
        state.dirty = true; state.errorKey = ""; render();
      });
      groupActions.append(allModelBtn);
      head.append(titleWrap, groupActions);
      const grid = doc.createElement("div");
      grid.setAttribute("class", "morph-grid");
      const itemEntries = [];
      for (const item of group.items) {
        const rowEl = doc.createElement("div");
        rowEl.setAttribute("class", "morph-row");
        rowEl.setAttribute("data-channel", item.name);
        const info = doc.createElement("div");
        info.setAttribute("class", "morph-info");
        const titleSpan = doc.createElement("span");
        titleSpan.setAttribute("class", "morph-title");
        const meta = doc.createElement("div");
        meta.setAttribute("class", "morph-meta");
        const codeEl = doc.createElement("code");
        codeEl.textContent = item.parent ? `${item.name} ← ${item.parent}` : item.name;
        let tagEl = null;
        if (item.tag) {
          tagEl = doc.createElement("span");
          tagEl.setAttribute("class", "morph-tag");
          tagEl.setAttribute("data-quality", item.tag);
          meta.append(codeEl, tagEl);
        } else {
          meta.append(codeEl);
        }
        info.append(titleSpan, meta);
        const seg = doc.createElement("div");
        seg.setAttribute("class", "source-seg");
        seg.setAttribute("role", "group");
        const choices = item.tag === "missing" ? ["off", "model"] : ["stock", "model"];
        const buttons = {};
        for (const choice of choices) {
          const btn = doc.createElement("button");
          btn.type = "button";
          btn.setAttribute("data-choice", choice);
          btn.addEventListener("click", () => {
            state.channelSources[item.name] = choice;
            state.dirty = true; state.errorKey = ""; render();
          });
          seg.append(btn);
          buttons[choice] = btn;
        }
        rowEl.append(info, seg);
        grid.append(rowEl);
        const entry = {item, rowEl, titleSpan, tagEl, seg, buttons, stockBtn: buttons.stock ?? null, offBtn: buttons.off ?? null, modelBtn: buttons.model};
        morphControls.set(item.name, entry);
        itemEntries.push(entry);
      }
      section.append(head, grid);
      list.append(section);
      morphGroups.push({group, section, titleEl, countEl, allStockBtn, allModelBtn, items: itemEntries});
    }
  }
  function clearPreview() {
    state.previewGeneration++; state.previewAbort?.abort(); get("preview").hidden = true; get("preview").removeAttribute("src");
    if (state.previewUrl) urls.revokeObjectURL(state.previewUrl); state.previewUrl = null; get("placeholder").hidden = false; get("empty-camera").hidden = false;
  }
  function persistPins() {
    try { storage?.setItem(PINNED_CHANNELS_KEY, JSON.stringify(state.pinnedChannels)); } catch {}
  }
  function togglePin(name) {
    if (typeof name !== "string" || !name) return;
    if (state.pinnedChannels.includes(name)) state.pinnedChannels = state.pinnedChannels.filter(item => item !== name);
    else state.pinnedChannels = [...state.pinnedChannels, name];
    persistPins();
    render();
  }
  function clearPins() {
    state.pinnedChannels = [];
    persistPins();
    render();
  }
  function resetPins() {
    state.pinnedChannels = [...PRIMARY_CHANNELS];
    try { storage?.removeItem?.(PINNED_CHANNELS_KEY); } catch {}
    persistPins();
    render();
  }
  function makeCompareRow(name) {
    const wrap = doc.createElement("div");
    wrap.setAttribute("class", "expr-compare");
    const makeItem = kind => {
      const item = doc.createElement("div"), head = doc.createElement("div"), labelEl = doc.createElement("span"), valEl = doc.createElement("span");
      const barWrap = doc.createElement("div"), bar = doc.createElement("progress");
      item.setAttribute("class", "expr-cmp-item"); item.setAttribute("data-kind", kind);
      head.setAttribute("class", "expr-cmp-head"); labelEl.setAttribute("class", "expr-cmp-label"); valEl.setAttribute("class", "expr-cmp-val");
      head.append(labelEl, valEl);
      barWrap.setAttribute("class", "expr-cmp-bar"); bar.max = 1; bar.value = 0; bar.setAttribute("aria-label", `${name} ${kind}`);
      barWrap.append(bar); item.append(head, barWrap);
      return {item, labelEl, valEl, bar};
    };
    const native = makeItem("native"), model = makeItem("model");
    wrap.append(native.item, model.item);
    return {wrap, native, model};
  }
  function makePinnedRows() {
    const key = state.pinnedChannels.join("/");
    if (pinnedKey === key) return;
    pinnedKey = key;
    for (const rowId of [...rows.keys()]) if (rowId.startsWith("outputs/")) rows.delete(rowId);
    get("outputs").replaceChildren();
    for (const name of state.pinnedChannels) {
      const meta = MORPH_META.get(name);
      const card = doc.createElement("label"), head = doc.createElement("div"), titleEl = doc.createElement("span");
      const headRight = doc.createElement("div"), originEl = doc.createElement("span"), pinBtn = doc.createElement("button");
      const reading = doc.createElement("div"), codeEl = doc.createElement("span"), output = doc.createElement("output");
      const meter = doc.createElement("div"), bar = doc.createElement("progress"), compare = makeCompareRow(name);
      card.setAttribute("class", "expr-spot-card"); card.setAttribute("data-channel", name);
      head.setAttribute("class", "expr-spot-head"); titleEl.setAttribute("class", "expr-spot-name");
      headRight.setAttribute("class", "expr-spot-head-right"); originEl.setAttribute("class", "expr-origin-pill");
      pinBtn.type = "button"; pinBtn.setAttribute("class", "expr-pin-btn"); pinBtn.setAttribute("data-channel", name);
      pinBtn.setAttribute("aria-pressed", "true"); pinBtn.textContent = "📌";
      pinBtn.addEventListener("click", event => { event?.preventDefault?.(); event?.stopPropagation?.(); togglePin(name); });
      headRight.append(originEl, pinBtn);
      head.append(titleEl, headRight);
      reading.setAttribute("class", "expr-spot-reading"); codeEl.setAttribute("class", "expr-spot-code"); codeEl.textContent = name;
      output.setAttribute("class", "expr-spot-val"); reading.append(codeEl, output);
      meter.setAttribute("class", "expr-meter-slot"); bar.max = 1; bar.value = 0; bar.setAttribute("aria-label", name);
      meter.append(bar); card.append(head, reading, meter, compare.wrap); get("outputs").append(card);
      rows.set(`outputs/${name}`, {output, bar, compare, name, cardEl: card, titleEl, originEl, pinBtn, meta, kind: "spot"});
    }
  }
  function makeRows() {
    makePinnedRows();
    const channels = state.status?.contract?.channels ?? DEFAULT_DIAG_CHANNELS, key = channels.join("/");
    if (rowKey === key) return; rowKey = key;
    for (const rowId of [...rows.keys()]) if (rowId.startsWith("channel-table/")) rows.delete(rowId);
    exprGroups.length = 0; exprRegionBtns.clear();
    get("channel-table").replaceChildren(); get("expr-regions").replaceChildren();
    const channelSet = new Set(channels), covered = new Set(), partitions = [];
    for (const group of DIAGNOSTIC_GROUPS) {
      const items = group.items.filter(item => channelSet.has(item.name));
      if (items.length) {
        for (const item of items) covered.add(item.name);
        partitions.push({id: group.id, shortKey: group.shortKey, title: group.title, items});
      }
    }
    const extra = channels.filter(name => !covered.has(name));
    if (extra.length) partitions.push({id: "other", shortKey: "regionOther", title: null, items: extra.map(name => ({name, label: null}))});
    if (state.exprRegion !== "all" && !partitions.some(g => g.id === state.exprRegion)) state.exprRegion = "all";
    const addRegionBtn = (id, labelKey) => {
      const btn = doc.createElement("button"); btn.type = "button";
      btn.setAttribute("class", "expr-region-btn"); btn.setAttribute("data-region", id);
      btn.addEventListener("click", () => { state.exprRegion = id; render(); });
      get("expr-regions").append(btn); exprRegionBtns.set(id, {btn, labelKey});
    };
    addRegionBtn("all", "regionAll");
    for (const g of partitions) addRegionBtn(g.id, g.shortKey);
    for (const g of partitions) {
      const groupEl = doc.createElement("section"), head = doc.createElement("div"), titleEl = doc.createElement("strong"), badgeEl = doc.createElement("span"), grid = doc.createElement("div");
      groupEl.setAttribute("class", "expr-group-card"); groupEl.setAttribute("data-group", g.id);
      head.setAttribute("class", "expr-group-head"); badgeEl.setAttribute("class", "expr-group-badge");
      head.append(titleEl, badgeEl); grid.setAttribute("class", "expr-pair-grid");
      const cells = [];
      for (const item of g.items) {
        const cell = doc.createElement("label"), top = doc.createElement("div"), metaWrap = doc.createElement("div");
        const itemTitle = doc.createElement("span"), codeEl = doc.createElement("span"), right = doc.createElement("div");
        const originEl = doc.createElement("span"), output = doc.createElement("output"), pinBtn = doc.createElement("button");
        const meter = doc.createElement("div"), bar = doc.createElement("progress"), compare = makeCompareRow(item.name);
        cell.setAttribute("class", "expr-cell"); cell.setAttribute("data-channel", item.name);
        top.setAttribute("class", "expr-cell-top"); metaWrap.setAttribute("class", "expr-cell-meta");
        itemTitle.setAttribute("class", "expr-cell-title"); codeEl.setAttribute("class", "expr-cell-code"); codeEl.textContent = item.name;
        metaWrap.append(itemTitle, codeEl);
        right.setAttribute("class", "expr-cell-right"); originEl.setAttribute("class", "expr-origin-pill"); output.setAttribute("class", "expr-cell-val");
        pinBtn.type = "button"; pinBtn.setAttribute("class", "expr-pin-btn"); pinBtn.setAttribute("data-channel", item.name);
        pinBtn.textContent = "📌";
        pinBtn.addEventListener("click", event => { event?.preventDefault?.(); event?.stopPropagation?.(); togglePin(item.name); });
        right.append(originEl, output, pinBtn); top.append(metaWrap, right);
        meter.setAttribute("class", "expr-meter-slot"); bar.max = 1; bar.value = 0; bar.setAttribute("aria-label", item.name);
        meter.append(bar); cell.append(top, meter, compare.wrap); grid.append(cell);
        const entry = {output, bar, compare, name: item.name, cellEl: cell, titleEl: itemTitle, originEl, pinBtn, meta: item, groupId: g.id, kind: "cell"};
        rows.set(`channel-table/${item.name}`, entry);
        cells.push(entry);
      }
      groupEl.append(head, grid); get("channel-table").append(groupEl);
      exprGroups.push({group: g, groupEl, titleEl, badgeEl, cells});
    }
  }
  const LORA_MODE_TO_PRESET = {tongue6: "lora_tongue", curated24: "lora_curated", all50: "lora_all50"};
  function loraModeLabel(mode) {
    return t({tongue6: "loraModeTongueTitle", curated24: "loraModeCuratedTitle", all50: "loraModeAll50Title"}[mode] ?? "loraModeCuratedTitle");
  }
  function formatLocalDateTime(iso) {
    if (!iso) return "";
    const d = new Date(iso);
    if (Number.isNaN(d.getTime())) return String(iso).replace("T", " ").slice(0, 16);
    const pad = n => String(n).padStart(2, "0");
    return `${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
  }
  function loraPresetTitle(presetId) {
    if (presetId === "lora_tongue") return t("loraPresetTongue");
    if (presetId === "lora_curated") return t("loraPresetCurated");
    if (presetId === "lora_all50") return t("loraPresetAll50");
    return "";
  }
  function formatLoraSessionOption(s, idx = 0) {
    const dt = formatLocalDateTime(s.created_at) || s.session_id;
    const presetTag = loraPresetTitle(s.preset_id) || loraModeLabel(s.suggested_mode).split(" · ")[0];
    const latestPrefix = idx === 0 ? `${t("loraSessionLatestTag")} · ` : "";
    const neutralMark = s.has_neutral ? "" : " ⚠";
    return `${latestPrefix}${dt} · ${presetTag} · ${s.usable_frames} ${t("frames")} · ${s.unique_steps} ${t("captureSteps")}${neutralMark}`;
  }
  function renderPersonalLora(current) {
    const lora = state.status?.personal_lora;
    const available = lora?.available === true;
    const legacyTrainAvailable = state.status?.training?.available !== false;
    get("lora-panel").hidden = !available;
    get("training-legacy-intro").hidden = available;
    get("training-legacy-steps").hidden = available;
    get("training-tools").hidden = !legacyTrainAvailable;
    if (!available) return;
    const running = lora.running === true;
    const sealed = Boolean(state.status?.capture_control?.sealed_c);
    const readOnly = Boolean(state.status?.read_only);
    const calibBusy = state.calib.active || state.calib.starting;
    const captureBusy = calibBusy || ["starting", "recording", "stopping"].includes(state.status?.capture_control?.state) || ["recording", "collecting"].includes(state.status?.recording?.state);
    const locked = !current.current || Boolean(state.busy) || Boolean(state.lora.busyAction) || state.downloadingDefault || state.pickingModel || sealed || readOnly || state.stoppedByUser;
    const stKey = {idle: "loraStateIdle", preparing: "loraStatePreparing", running: "loraStateRunning", cancelling: "loraStateCancelling", completed: "loraStateCompleted", cancelled: "loraStateCancelled", failed: "loraStateFailed"}[lora.state ?? "idle"] ?? "loraStateIdle";
    get("lora-state-pill").textContent = t(stKey);
    get("lora-state-pill").setAttribute("data-state", running ? "connecting" : lora.state === "completed" ? "running" : "stopped");
    const baseReady = lora.base_model?.compatible === true;
    get("lora-base-strip").setAttribute("data-ready", String(baseReady));
    get("lora-base-badge").textContent = t(baseReady ? "loraBaseReady" : "loraBaseMissing");
    const baseFile = lora.base_model?.path ? lora.base_model.path.split(/[\\/]/).pop() : "";
    get("lora-base-info").textContent = baseReady
      ? `${t(lora.base_model.from_personal_parent ? "loraBaseInfoFromPersonal" : "loraBaseInfoReady")} ${baseFile}`
      : t("loraBaseInfoMissing");
    get("lora-go-tracking").hidden = baseReady;
    get("lora-go-tracking").disabled = state.stoppedByUser;
    const canRestoreBase = Boolean(lora.active_is_personal && lora.active_base_model_path && baseReady);
    get("lora-restore-base").hidden = !canRestoreBase;
    get("lora-restore-base").disabled = locked || running || captureBusy;
    const sessions = Array.isArray(lora.sessions) ? lora.sessions : [];
    let pendingSessionUnresolved = false;
    if (state.lora.pendingSessionId) {
      const matched = sessions.find(s => s.session_id === state.lora.pendingSessionId);
      if (matched) {
        state.lora.sessionPath = matched.path;
        if (matched.suggested_mode) state.lora.mode = matched.suggested_mode;
        state.lora.pendingSessionId = "";
      } else {
        pendingSessionUnresolved = true;
      }
    }
    const sessionExplicitlyMissing = Boolean(state.lora.sessionPath && !sessions.some(s => s.path === state.lora.sessionPath));
    if (!state.lora.sessionPath && !pendingSessionUnresolved && sessions.length) state.lora.sessionPath = sessions[0].path;
    const shownMode = running && lora.mode ? lora.mode : state.lora.mode;
    const shownSessionPath = running && lora.session_path ? lora.session_path : state.lora.sessionPath;
    for (const [id, mode] of [["lora-mode-tongue6", "tongue6"], ["lora-mode-curated24", "curated24"], ["lora-mode-all50", "all50"]]) {
      const selected = shownMode === mode;
      get(id).disabled = locked || running;
      get(id).setAttribute("aria-pressed", String(selected));
      get(id).setAttribute("class", `preset-card${selected ? " active" : ""}`);
    }
    const sKey = JSON.stringify([state.language, sessions.map(s => [s.path, s.preset_id, s.usable_frames, s.unique_steps, s.has_neutral, s.suggested_mode, s.created_at])]);
    if (sKey !== state.lora.sessionsKey) {
      state.lora.sessionsKey = sKey;
      const sel = get("lora-session");
      sel.replaceChildren();
      if (!sessions.length) {
        const opt = doc.createElement("option");
        opt.value = "";
        opt.textContent = t("loraSessionEmpty");
        sel.append(opt);
      } else {
        for (const [idx, s] of sessions.entries()) {
          const opt = doc.createElement("option");
          opt.value = s.path;
          opt.textContent = formatLoraSessionOption(s, idx);
          sel.append(opt);
        }
      }
    }
    get("lora-session").value = shownSessionPath;
    get("lora-session").disabled = locked || running || !sessions.length;
    const targetPresetId = LORA_MODE_TO_PRESET[state.lora.mode] ?? "lora_curated";
    const presetReady = availablePresets().some(p => p.id === targetPresetId);
    get("lora-go-record").disabled = locked || running || captureBusy || !presetReady;
    get("lora-refresh").disabled = locked || running;
    const chosenSession = sessions.find(s => s.path === shownSessionPath) ?? null;
    get("lora-session-hint").textContent = !presetReady ? t("loraErrPresetsLoading")
      : chosenSession && !chosenSession.has_neutral ? t("loraSessionNoNeutral")
      : t("loraSessionHintDefault");
    const hasMismatch = Boolean(!pendingSessionUnresolved && chosenSession && chosenSession.has_neutral && chosenSession.suggested_mode && shownMode !== chosenSession.suggested_mode);
    get("lora-mismatch-bar").hidden = !hasMismatch || running;
    if (hasMismatch) {
      const sugLabel = loraModeLabel(chosenSession.suggested_mode).split(" · ")[0];
      get("lora-mismatch-text").textContent = `${t("loraMismatchWarning")} ${sugLabel}`;
      get("lora-match-scope").disabled = locked || running;
    }
    const noHwGpu = lora.has_hardware_gpu === false;
    get("lora-backend-wgpu").disabled = noHwGpu;
    get("lora-backend-wgpu").textContent = t(noHwGpu ? "loraBackendWgpuUnavailable" : "loraBackendWgpu");
    if (noHwGpu && state.lora.backend === "wgpu") state.lora.backend = "auto";
    const shownBackend = running && lora.backend_req ? lora.backend_req : state.lora.backend;
    get("lora-backend").value = shownBackend;
    get("lora-backend").disabled = locked || running;
    const showStoppedNotice = !current.running && !running && state.lora.stoppedLiveNotice;
    get("lora-live-notice").hidden = (!current.running && !showStoppedNotice) || running;
    get("lora-live-notice").textContent = t(showStoppedNotice ? "loraStoppedTrackingAfterFail" : "loraLiveNotice");
    const startDisabled = locked || running || captureBusy || pendingSessionUnresolved || sessionExplicitlyMissing || !baseReady || !chosenSession || !chosenSession.has_neutral;
    get("lora-start").disabled = startDisabled;
    get("lora-start").hidden = running;
    const startReasonKey = (!running && startDisabled && current.current && !sealed && !readOnly && !state.stoppedByUser && !state.busy)
      ? (state.lora.busyAction ? "loraStartReasonBusy" : calibBusy ? "loraStartReasonCalib" : pendingSessionUnresolved ? (state.lora.refreshPending ? "loraStartReasonSyncing" : "loraStartReasonNotFound") : sessionExplicitlyMissing ? "loraStartReasonSessionMissing" : !baseReady ? "loraStartReasonBase" : captureBusy ? "loraStartReasonCapture" : !chosenSession ? "loraStartReasonSession" : !chosenSession.has_neutral ? "loraStartReasonNeutral" : "")
      : "";
    get("lora-start-reason").hidden = !startReasonKey;
    const reasonText = startReasonKey ? t(startReasonKey) : "";
    if (get("lora-start-reason").textContent !== reasonText) get("lora-start-reason").textContent = reasonText;
    get("lora-cancel").hidden = !running;
    get("lora-cancel").disabled = !current.current || !running || readOnly || sealed || lora.state === "cancelling" || state.stoppedByUser;
    get("lora-cancel").textContent = t(lora.state === "cancelling" ? "loraStateCancelling" : "cancel");
    const prog = lora.progress;
    get("lora-progress-box").hidden = !running || !prog;
    if (running && prog) {
      const phaseText = prog.phase === "training"
        ? `${t("loraPhaseTraining")} · ${prog.epoch} / ${prog.total_epochs}`
        : t({loading: "loraPhaseLoading", preparing: "loraPhasePreparing", epoch0: "loraPhaseEpoch0", exporting: "loraPhaseExporting", done: "loraPhaseDone"}[prog.phase] ?? "loraPhaseTraining");
      const devTag = prog.backend === "wgpu" ? "GPU"
        : (prog.backend === "cpu-flex" || prog.backend === "cpu") ? "CPU"
        : prog.backend === "auto" ? t("loraBackendDetecting") : prog.backend;
      const etaPart = (prog.phase === "training" && prog.epoch >= 2 && prog.total_epochs > prog.epoch && prog.elapsed_s > 0)
        ? ` · ${t("loraProgressEtaPrefix")}${Math.max(1, Math.round((prog.elapsed_s / prog.epoch) * (prog.total_epochs - prog.epoch)))}${t("loraProgressEtaSuffix")}`
        : "";
      if (get("lora-progress-phase").textContent !== phaseText) get("lora-progress-phase").textContent = phaseText;
      const metaText = `${devTag} · ${prog.n_frames} ${t("frames")} · ${fixed(prog.elapsed_s, 1)} s${etaPart}`;
      if (get("lora-progress-meta").textContent !== metaText) get("lora-progress-meta").textContent = metaText;
      const bar = get("lora-progress");
      bar.setAttribute("aria-label", t("loraProgressAriaLabel"));
      bar.max = Math.max(1, prog.total_epochs || 30);
      if (["loading", "preparing", "epoch0"].includes(prog.phase)) {
        bar.removeAttribute("value");
      } else {
        bar.value = prog.phase === "exporting" || prog.phase === "done" ? (prog.total_epochs || 30) : (prog.epoch || 0);
      }
    }
    const models = Array.isArray(lora.models) ? lora.models : [];
    const summary = !running && lora.state === "completed" ? lora.summary : null;
    get("lora-result-box").hidden = !summary;
    if (summary) {
      const alreadyActive = models.some(m => m.active && m.path === summary.out_onnx) || (state.config?.model_path ?? "").trim() === summary.out_onnx;
      const resTitle = t(summary.kept_epoch0 ? "loraResultTitleKeptBase" : "loraResultTitleImproved");
      if (get("lora-result-title").textContent !== resTitle) get("lora-result-title").textContent = resTitle;
      const devTag = summary.backend === "wgpu" ? "GPU" : "CPU";
      const bestPart = summary.kept_epoch0 ? "" : ` · ${t("loraBestPass")} ${summary.best_epoch}`;
      get("lora-result-metrics").textContent = `${devTag} · ${fixed(summary.elapsed_s, 1)} s · ${summary.n_total_frames} ${t("frames")}${bestPart}`;
      get("lora-result-note").textContent = alreadyActive
        ? t("loraResultNoteAlreadyActive")
        : t(summary.kept_epoch0 ? "loraResultNoteKeptBase" : "loraResultNoteImproved");
      get("lora-apply-latest").hidden = alreadyActive;
      get("lora-apply-latest").disabled = locked || captureBusy || alreadyActive;
    }
    const committedModel = (state.config?.model_path ?? "").trim();
    if (state.lora.switchTargetPath && state.config && committedModel !== state.lora.switchTargetPath) {
      state.lora.switchMsgKey = "";
      state.lora.switchTargetPath = "";
    }
    get("lora-switch-banner").hidden = !state.lora.switchMsgKey;
    const swText = state.lora.switchMsgKey ? t(state.lora.switchMsgKey) : "";
    if (get("lora-switch-text").textContent !== swText) get("lora-switch-text").textContent = swText;
    get("lora-switch-go-tracking").disabled = state.stoppedByUser;
    get("lora-switch-go-diag").hidden = !current.running;
    get("lora-switch-go-diag").disabled = state.stoppedByUser;
    const rawLoraErr = state.lora.error || lora.error || "";
    get("lora-error-box").hidden = !rawLoraErr;
    get("lora-error").hidden = !rawLoraErr;
    const errText = rawLoraErr ? errorMessage(state.language, rawLoraErr) : "";
    if (get("lora-error").textContent !== errText) get("lora-error").textContent = errText;
    get("lora-error-diag").hidden = !rawLoraErr;
    get("lora-models-section").hidden = !models.length;
    const mKey = JSON.stringify([state.language, locked, running, captureBusy, models.map(m => [m.path, m.active, m.mode, m.created_at, m.n_frames, m.backend, m.kept_epoch0])]);
    if (mKey !== state.lora.modelsKey) {
      state.lora.modelsKey = mKey;
      const list = get("lora-models-list");
      list.replaceChildren();
      for (const m of models) {
        const row = doc.createElement("div");
        row.setAttribute("class", "lora-model-item");
        row.setAttribute("data-active", String(m.active === true));
        const meta = doc.createElement("div");
        meta.setAttribute("class", "lora-model-meta");
        const nameEl = doc.createElement("strong");
        const dt = formatLocalDateTime(m.created_at);
        const scopeShort = loraModeLabel(m.mode).split(" · ")[0];
        nameEl.textContent = dt ? `${scopeShort} · ${dt}` : scopeShort;
        if (m.kept_epoch0) {
          const basePill = doc.createElement("span");
          basePill.setAttribute("class", "lora-model-base-pill");
          basePill.textContent = t("loraModelBaseOnly");
          nameEl.append(basePill);
        }
        nameEl.setAttribute("title", m.path);
        const infoEl = doc.createElement("span");
        const devTag = m.backend === "wgpu" ? "GPU" : m.backend ? "CPU" : "";
        infoEl.textContent = [m.name, m.n_frames ? `${m.n_frames} ${t("frames")}` : "", devTag].filter(Boolean).join(" · ");
        meta.append(nameEl, infoEl);
        const acts = doc.createElement("div");
        acts.setAttribute("class", "actions");
        if (m.active) {
          const badge = doc.createElement("span");
          badge.setAttribute("class", "lora-model-active-pill");
          badge.textContent = t("loraModelActive");
          acts.append(badge);
        } else {
          const useBtn = doc.createElement("button");
          useBtn.type = "button";
          useBtn.textContent = t("loraModelUse");
          useBtn.disabled = locked || running || captureBusy;
          useBtn.addEventListener("click", () => void applyPersonalModel(m.path));
          const delBtn = doc.createElement("button");
          delBtn.type = "button";
          delBtn.textContent = t("loraModelDelete");
          delBtn.disabled = locked || running || captureBusy;
          delBtn.addEventListener("click", () => void deletePersonalModel(m.path));
          acts.append(useBtn, delBtn);
        }
        row.append(meta, acts);
        list.append(row);
      }
    }
  }
  function renderTraining(current) {
    renderPersonalLora(current);
    const training = state.status?.training, spec = training?.operations ?? {}, key = JSON.stringify(spec);
    if (key !== specKey) {
      specKey = key; get("train-action").replaceChildren();
      for (const action of Object.keys(spec)) { const option = doc.createElement("option"); option.value = action; option.textContent = t(action); get("train-action").append(option); }
      if (Object.keys(spec).length) get("train-action").value = Object.keys(spec)[0];
      buildTrainInputs();
    }
    for (const option of get("train-action").children) option.textContent = t(option.value);
    for (const [name, item] of trainInputs) { item.label.textContent = fieldLabel(name); for (const option of item.input.children ?? []) option.textContent = choiceLabel(option.value); }
    const active = training?.running === true;
    get("train-start").disabled = !current.current || !Object.keys(spec).length || active || Boolean(state.busy) || state.stoppedByUser;
    get("train-cancel").disabled = !current.current || !active || Boolean(state.busy) || state.stoppedByUser;
    get("train-state").textContent = !Object.keys(spec).length ? t("trainUnavailable") : t(training?.state ?? "idle");
    get("train-error").hidden = !training?.error; get("train-error").textContent = training?.error ? errorMessage(state.language, training.error) : "";
    get("train-result").textContent = training?.result ? JSON.stringify(training.result) : "";
    get("training-status").hidden = !active && !training?.error && !training?.result;
    get("train-cancel").hidden = !active;
  }
  function buildTrainInputs() {
    const previous = Object.fromEntries([...trainInputs].map(([key, item]) => [key, item.input.value]));
    trainInputs.clear(); get("train-inputs").replaceChildren();
    for (const field of state.status?.training?.operations?.[get("train-action").value] ?? []) {
      const wrapper = doc.createElement("label"), label = doc.createElement("span"), input = doc.createElement(field.choices ? "select" : "input");
      if (field.choices) for (const value of field.choices) { const option = doc.createElement("option"); option.value = value; option.textContent = choiceLabel(value); input.append(option); }
      label.textContent = fieldLabel(field.name); input.value = previous[field.name] ?? field.default ?? ""; if (!field.choices) input.type = field.type ?? "text";
      input.required = field.required === true; wrapper.append(label, input); get("train-inputs").append(wrapper); trainInputs.set(field.name, {input, label});
    }
  }
  function availablePresets() {
    const external = state.status?.external_guide;
    if (!external) {
      if (state.status?.capture_control?.sealed_c) return state.presets;
      return state.presets.length || isCalibPreset()
        ? [...allCalibPresets(), ...state.presets]
        : [];
    }
    const name = {zh:`本轮研究采集（${external.role}）`,en:`Research round ${external.role}`};
    const steps = external.steps.map(step => ({id:step.action, demo_id:step.visual.demo_prompt_ids[0],
      title:{zh:step.text,en:state.reference?.poses?.find(p=>p.id===step.visual.demo_prompt_ids[0])?.title?.en ?? step.action}}));
    return [{id:external.case,name,description:{zh:"这一轮的动作和顺序已经固定。其他预设可以预览，不影响本轮。",
      en:"This round's actions and order are fixed. You can preview other presets without affecting it."},steps},...state.presets];
  }
  function selectedPreset() { return availablePresets().find(p=>p.id===state.selectedPreset); }
  function renderCapturePlan(current) {
    const presets = availablePresets(), external = state.status?.external_guide, record = state.status?.recording;
    const calibActive = state.calib.active || state.calib.starting;
    const active = external?.running === true || ["recording","collecting"].includes(record?.state) || calibActive;
    if (external && (state.externalCase !== external.case || active)) {
      state.selectedPreset=external.case; state.externalCase=external.case; state.presetPreview=false;
    } else if (calibActive) {
      state.selectedPreset=state.calib.presetId; state.presetPreview=false;
    } else if (active && record?.guide?.preset_id) { state.selectedPreset=record.guide.preset_id; state.presetPreview=false; }
    if (!state.selectedPreset && presets.length) state.selectedPreset=presets.some(p=>p.id==="complete")?"complete":presets[0].id;
    const language=state.language==="en"?"en":"zh", selector=get("capture-preset");
    const personalInfo = state.status?.model?.personal_head ?? null;
    const calibSummary = preset => {
      if (!personalInfo || !CALIB_PRESET_MAP.has(preset.id)) return "";
      if (preset.groupId) {
        const g = personalInfo.groups?.find(x => x.id === preset.groupId);
        return g && g.calibrated_count > 0 ? ` · ${t("headBadgeActive")} ${g.calibrated_count}/${g.total_count}` : "";
      }
      const n = personalInfo.calibrated_channels?.length ?? 0;
      return n > 0 ? ` · ${t("headBadgeActive")} ${n}/24` : "";
    };
    const key=JSON.stringify([state.language,presets.map(p=>[p.id,p.name,p.steps.length,calibSummary(p)])]);
    if (key!==state.presetOptionsKey) {
      state.presetOptionsKey=key; selector.replaceChildren();
      for(const preset of presets) {const option=doc.createElement("option");option.value=preset.id;
        option.textContent=`${preset.name[language]} · ${preset.steps.length} ${t("captureSteps")}${calibSummary(preset)}`;selector.append(option);}
    }
    selector.value=state.selectedPreset ?? ""; selector.disabled=active ||
      state.status?.capture_control?.sealed_c || ["starting","stopping"].includes(state.status?.capture_control?.state) || Boolean(state.busy) || !presets.length;
    const preset=selectedPreset();
    const calibSteps = isCalibPreset() ? currentCalibPreset().steps : [];
    const progress = isCalibPreset() && (state.calib.active || state.calib.phase === "done")
      ? {
          total: calibSteps.length,
          current: state.calib.phase === "done" ? calibSteps.length : Math.min(state.calib.index + 1, calibSteps.length),
          active: state.calib.active,
          phaseKey: state.calib.paused ? "capturePaused"
            : state.calib.phase === "prepare" ? "capturePrepare"
            : state.calib.phase === "hold" ? "captureHold"
            : state.calib.phase === "done" ? "visualdone" : "captureIdle",
        }
      : captureProgress(current.current?state.status:null,preset,state.presetPreview);
    get("capture-progress-label").textContent=t("captureProgress");
    get("capture-preset-label").textContent=t("capturePreset");
    get("capture-progress-phase").textContent=t(current.current?progress.phaseKey:"offline");
    get("capture-progress-count").textContent=progress.phaseKey==="captureFree"?"—":`${progress.current} / ${progress.total}`;
    get("capture-progress").max=Math.max(1,progress.total); get("capture-progress").value=progress.current;
    get("capture-progress").setAttribute("aria-label",`${t("captureProgress")}: ${progress.current} / ${progress.total}`);
    get("capture-preset-description").textContent=(preset?.description?.[language] ?? "")+
      (state.status?.read_only && preset?.id!==external?.case ? ` ${t("capturePreviewOnly")}` : "");
    get("capture-plan-order-title").textContent=`${t("captureOrder")} · ${preset?.steps.length ?? 0} ${t("captureSteps")}`;
    const listKey=JSON.stringify([state.selectedPreset,state.language,preset?.steps]);
    if (listKey!==state.presetListKey) {
      state.presetListKey=listKey; get("capture-action-list").replaceChildren();
      get("guide-select").replaceChildren();
      for (const [index, step] of (preset?.steps ?? []).entries()) {
        const item=doc.createElement("li"), option=doc.createElement("option");
        item.textContent=step.title?.[language] ?? step.prepare?.[language] ?? step.id;
        option.value=String(index); option.textContent=`${index+1}. ${item.textContent}`;
        get("capture-action-list").append(item); get("guide-select").append(option);
      }
    }
    const guide=record?.guide, total=preset?.steps.length ?? 0;
    const index=state.calib.active ? state.calib.index : active ? guide?.index ?? 0 : state.startStep;
    const show=total>0 && !external && !state.status?.read_only && !state.status?.capture_control?.sealed_c &&
      (state.calib.active ? true : active ? Boolean(guide?.step) && !record.evaluation_only : (!isCalibPreset() && get("guide-enabled").checked));
    get("capture-step-nav").hidden=!show;
    for (const [optIdx, opt] of [...get("guide-select").children].entries()) {
      opt.disabled = state.calib.active && optIdx > state.calib.maxIndex;
    }
    get("guide-select").value=String(index);
    get("guide-select").disabled=!show || !current.current || Boolean(state.busy) || state.calib.starting ||
      ["starting","stopping"].includes(state.status?.capture_control?.state);
    get("guide-prev").disabled=get("guide-select").disabled || index<=0;
    get("guide-next").disabled=get("guide-select").disabled || index+1>=total || (state.calib.active && index+1>state.calib.maxIndex);
    for(const [index,item] of [...get("capture-action-list").children].entries()) {
      if(progress.current===index+1)item.setAttribute("aria-current","step");else item.removeAttribute("aria-current");
    }
  }
  function selectPreset(id) {
    if (get("capture-preset").disabled || !availablePresets().some(p=>p.id===id)) return;
    previewPreset(id);
    render();
  }
  function previewPreset(id) {
    const kindOf = pid => isCalibPreset(pid) ? "calib" : isLoraPreset(pid) ? "lora" : "record";
    const wasKind = kindOf(state.selectedPreset);
    const nowKind = kindOf(id);
    const nowCalib = nowKind === "calib";
    const curPrep = Number(get("guide-prepare").value);
    if (wasKind !== nowKind) {
      if (wasKind === "calib" && Number.isFinite(curPrep) && curPrep >= 2 && curPrep <= 30) state.calibPrepareSeconds = curPrep;
      else if (wasKind === "lora" && Number.isFinite(curPrep) && curPrep >= 3 && curPrep <= 30) state.loraPrepareSeconds = curPrep;
      else if (wasKind === "record" && Number.isFinite(curPrep) && curPrep >= 3 && curPrep <= 30) state.recordPrepareSeconds = curPrep;
      const nextPrep = nowKind === "calib" ? state.calibPrepareSeconds : nowKind === "lora" ? state.loraPrepareSeconds : state.recordPrepareSeconds;
      get("guide-prepare").value = String(nextPrep);
    }
    if (wasKind !== "lora" && nowKind === "lora" && !["recording", "collecting"].includes(state.status?.recording?.state)) {
      state.lora.savedRecordOptions = {
        guided: get("guide-enabled").checked,
        labelStage: get("label-stage").value,
        receiveResults: get("receive-results").checked,
      };
      get("guide-enabled").checked = true;
      get("label-stage").value = "raw_only";
      get("receive-results").checked = false;
    } else if (wasKind === "lora" && nowKind !== "lora" && state.lora.savedRecordOptions && !["recording", "collecting"].includes(state.status?.recording?.state)) {
      get("guide-enabled").checked = state.lora.savedRecordOptions.guided;
      get("label-stage").value = state.lora.savedRecordOptions.labelStage || "raw_only";
      get("receive-results").checked = state.lora.savedRecordOptions.receiveResults;
      state.lora.savedRecordOptions = null;
    }
    if (nowCalib && !state.calib.active) {
      state.calib.phase = "idle";
      state.calib.messageKey = "";
      state.calib.error = "";
      state.calib.errorKey = "";
    }
    state.selectedPreset=id; state.presetPreview=true; state.startStep=0;
    const first=(nowCalib ? currentCalibPreset(id) : selectedPreset()).steps[0];
    state.referenceSelected=first.demo_id ?? first.id;
    state.referenceAnimated=false;
    if (id==="continuation" && state.continuation) {
      get("person_id").value=state.continuation.person_id;
      get("label-stage").value=state.continuation.label_stage;
      get("guide-enabled").checked=true;
    }
  }
  async function loadPresets() {
    try {
      const result=await requestJson(fetcher,"/api/presets");
      if (!state.destroyed) {
        state.presets=result.presets;
        state.continuation=result.continuation;
        if ((!state.selectedPreset && result.default==="continuation") ||
            (result.sealed_c && state.selectedPreset!==result.default)) previewPreset(result.default);
        if (state.selectedPreset==="continuation" && !result.continuation &&
            state.status?.recording?.state!=="recording") previewPreset(result.default);
      }
    }
    catch(error) {if(!state.destroyed)state.error=error.message;}
    finally {if(!state.destroyed)render();}
  }
  function selectStep(index) {
    const step=selectedPreset()?.steps[index];
    if (get("guide-select").disabled || !step) return;
    if (state.calib.active) {
      if (index >= 0 && index <= state.calib.maxIndex) return jumpCalibStep(index);
      render();
      return;
    }
    if (state.status?.recording?.state==="recording") return record("select_step",index);
    state.startStep=index; state.referenceSelected=step.demo_id ?? step.id;
    state.referenceAnimated=false; render();
  }
  function renderCalibControls(current) {
    get("guide-prepare").setAttribute("min", "2");
    const calib = state.calib, active = calib.active, starting = calib.starting;
    const language = state.language === "en" ? "en" : "zh";
    const calibPreset = currentCalibPreset();
    const steps = calibPreset.steps;
    const step = steps[calib.index];
    const automatic = get("guide-mode").value !== "manual";
    const prepare = Number(get("guide-prepare").value || state.calibPrepareSeconds || 3);
    const hasHeadset = Boolean(get("headset_host").value.trim());
    const hasModel = Boolean(get("model_path").value.trim());
    const liveWithFonc = current.running && !state.status?.capture_only && state.status?.model?.fonc_enabled === true;
    const wrongLiveModel = current.running && !state.status?.capture_only && state.status?.model?.fonc_enabled === false;
    const personalInfo = state.status?.model?.personal_head ?? null;
    const personalActive = state.status?.model?.personal_head_active === true || personalInfo?.active === true;
    const calibratedCount = Array.isArray(personalInfo?.calibrated_channels) ? personalInfo.calibrated_channels.length : (personalActive ? 6 : 0);
    const groupInfo = calibPreset.groupId ? personalInfo?.groups?.find(g => g.id === calibPreset.groupId) : null;
    const groupCalibrated = Boolean(groupInfo && groupInfo.calibrated_count > 0);

    get("record-consent-row").hidden = true;
    get("record-options").hidden = true;
    get("record-continue").hidden = true;
    get("guide-setup").hidden = active || starting || state.status?.read_only === true;
    get("guide-prepare-field").hidden = !automatic;
    get("record-start").textContent = t("calibStart");
    get("record-start").hidden = active || starting;
    const loraBusyOrRunning = state.status?.personal_lora?.running === true || Boolean(state.lora.busyAction);
    const unverifiedPreview = current.running && state.status?.capture_only === true
      && !(state.status?.active_target?.session_id && state.status?.active_target?.service_generation);
    get("record-start").disabled = !current.current || state.stoppedByUser || loraBusyOrRunning || active || starting || Boolean(state.busy) ||
      unverifiedPreview || !hasHeadset || !hasModel || wrongLiveModel || (automatic && !(prepare >= 2 && prepare <= 30));
    get("record-stop").hidden = true;
    get("record-stop").disabled = true;
    get("record-cancel").textContent = t("calibCancel");
    get("record-cancel").hidden = !(active || starting);
    get("record-cancel").disabled = !current.current || state.stoppedByUser || !(active || starting);
    get("calib-reset-group").hidden = active || starting || !state.status?.model?.fonc_enabled || !calibPreset.groupId || !groupCalibrated;
    get("calib-reset-group").disabled = !current.current || state.stoppedByUser || active || starting || Boolean(state.busy) || !state.status?.model?.fonc_enabled || !groupCalibrated;
    get("calib-reset").hidden = active || starting || !state.status?.model?.fonc_enabled;
    get("calib-reset").disabled = !current.current || state.stoppedByUser || active || starting || Boolean(state.busy) || !state.status?.model?.fonc_enabled;
    get("capture-stop").disabled = get("stop").disabled;

    get("record-state").textContent = !current.current ? t("offline")
      : starting ? t("calibStarting")
      : active ? t("calibStateActive")
      : personalActive ? `${t("calibStateDone")} (${calibratedCount}/24)` : "";

    let nextKey = "calibReadyAutoStart";
    if (loraBusyOrRunning) nextKey = "loraRunningTrackingNotice";
    else if (!hasHeadset) nextKey = "recordNeedHeadset";
    else if (!hasModel) nextKey = "calibNeedModel";
    else if (wrongLiveModel) nextKey = "calibWrongModel";
    else if (calib.messageKey) nextKey = calib.messageKey;
    else if (liveWithFonc) nextKey = "calibReadyLive";
    get("record-next").textContent = active || starting ? "" : t(nextKey);

    get("record-error").hidden = !calib.error && !calib.errorKey;
    get("record-error").textContent = calib.errorKey ? t(calib.errorKey) : calib.error ? errorMessage(state.language, calib.error) : "";
    get("receive-results-warning").hidden = true;

    const isSkippable = Boolean(step?.skippable);
    const isLastStep = calib.index === steps.length - 1;
    const isFinishing = calib.phase === "finishing";
    const stepTitle = step ? (step.title[language] ?? step.id) : "";
    const stepInstruction = step ? (step.instruction[language] ?? "") : "";
    const prompt = active && step
      ? isFinishing
        ? t("calibFinishing")
        : `${t(calib.paused ? "autoPaused" : calib.phase === "hold" ? "autoHold" : "autoPrepare")} ${stepTitle}`
      : "";
    get("guide").hidden = !active || !current.current || !prompt;
    get("guide-step").textContent = prompt;
    if (active) {
      const hintKey = isFinishing ? "calibFinishingHelp"
        : calib.paused ? "calibPausedHelp"
        : calib.phase === "hold" ? (isLastStep ? "calibFinalHoldHelp" : "calibHoldHelp")
        : calib.automatic ? "calibAutoPrepareHelp"
        : "calibManualPrepareHelp";
      get("guide-hint").textContent = t(hintKey);
      const showCountdown = !isFinishing && !calib.paused && (calib.phase === "hold" || calib.automatic);
      get("guide-countdown").hidden = !showCountdown;
      if (isFinishing) {
        get("guide-progress").value = 1;
      } else if (calib.phase === "hold") {
        get("guide-countdown").textContent = `${calib.collected} / ${TONGUE_CALIB_FRAMES}`;
        get("guide-progress").value = calib.collected / TONGUE_CALIB_FRAMES;
      } else {
        const secs = Math.max(1, Math.ceil(calib.prepareRemainingMs / 1000));
        get("guide-countdown").textContent = `${secs} ${t("guideSeconds")}`;
        get("guide-progress").value = calib.prepareTotalMs > 0 ? 1 - calib.prepareRemainingMs / calib.prepareTotalMs : 0;
      }
    }
    get("guide-pause").hidden = !active;
    get("guide-pause").disabled = !active || !current.current || isFinishing;
    get("guide-pause").textContent = t(calib.paused ? "guideResume" : "guidePause");

    const canReady = active && !isFinishing && !calib.paused && !calib.automatic && calib.phase === "prepare";
    get("guide-ready").hidden = !canReady;
    get("guide-ready").disabled = !canReady || !current.current;
    get("guide-finish").hidden = true;
    get("guide-finish").disabled = true;
    get("guide-confirm").hidden = true;
    get("guide-confirm").disabled = true;
    const canSkip = active && isSkippable && !isFinishing;
    get("guide-skip").textContent = t("calibSkipPose");
    get("guide-skip").hidden = !canSkip;
    get("guide-skip").disabled = !canSkip || !current.current || calib.actionInFlight;

    const available = Boolean(speech && Utterance);
    get("voice-enabled").disabled = !available;
    get("voice-info").textContent = t(!available ? "voiceUnavailable" : get("voice-enabled").checked ? "voiceReady" : "voiceOff");
    const voiceKey = active && !isFinishing && !calib.paused && current.current && available && get("voice-enabled").checked && prompt
      ? `calib/${calib.runId}/${calib.index}/${calib.phase}/${state.language}` : null;
    if (voiceKey !== state.spoken) {
      speech?.cancel(); state.spoken = voiceKey;
      if (voiceKey) {
        const sep = state.language === "en" ? ". " : "。";
        const spokenText = calib.phase === "prepare" && stepInstruction ? `${prompt}${sep}${stepInstruction}` : prompt;
        const utterance = new Utterance(spokenText);
        utterance.lang = state.language === "en" ? "en-US" : "zh-CN";
        speech.speak(utterance);
      }
    }
  }
  function renderRecord(current) {
    if (isCalibPreset() && !state.status?.capture_control?.sealed_c && !state.status?.external_guide) {
      get("lora-capture-done").hidden = true;
      renderCalibControls(current);
      return;
    }
    get("record-consent-row").hidden = false;
    get("record-options").hidden = false;
    get("calib-reset-group").hidden = true;
    get("calib-reset").hidden = true;
    get("guide-prepare").setAttribute("min", "3");
    const record = state.status?.recording, active = record?.state === "recording" || record?.state === "collecting";
    const managed = state.status?.managed_capture, control = state.status?.capture_control;
    const pending = ["starting","recording","stopping"].includes(control?.state);
    const sealed = control?.sealed_c, spent = sealed && control.state!=="idle";
    const eyePreviewRunning = current.running && state.status?.capture_only === true && (state.status?.active_camera || "mouth") !== "mouth";
    const incompatibleInput = current.running && ((managed && state.status?.source_mode !== "live") || eyePreviewRunning);
    const automatic=get("guide-mode").value!=="manual", guided=get("guide-enabled").checked;
    const prepare=Number(get("guide-prepare").value || 7);
    get("guide-setup").hidden=active || pending || !guided || state.status?.read_only===true;
    get("guide-prepare-field").hidden=!automatic;
    if (isLoraPreset()) get("guide-enabled").checked = true;
    const loraBusyOrRunning = state.status?.personal_lora?.running === true || Boolean(state.lora.busyAction);
    get("record-start").disabled = !current.current || state.stoppedByUser || loraBusyOrRunning || incompatibleInput || !managed && (!current.running || state.status?.connected !== true || state.status?.source_mode !== "live") || active || pending || Boolean(state.busy) || state.dirty && !managed || !get("record-consent").checked || !get("person_id").value.trim() || (guided || isLoraPreset()) && automatic && !(prepare>=3 && prepare<=30);
    if (sealed && (spent || state.selectedPreset!==control.preset_id)) get("record-start").disabled = true;
    get("record-stop").disabled = !current.current || state.stoppedByUser || !(active || pending) || control?.state==="stopping" || Boolean(state.busy); get("record-cancel").disabled = get("record-stop").disabled;
    get("record-start").hidden = active || pending; get("record-stop").hidden = !(active || pending); get("record-cancel").hidden = !(active || pending);
    get("record-consent").disabled = active || pending || spent || Boolean(state.busy); get("person_id").disabled = get("record-consent").disabled;
    get("guide-enabled").disabled = sealed || isLoraPreset() || active || pending || Boolean(state.busy);
    get("label-stage").disabled = sealed || active || pending || Boolean(state.busy);
    get("receive-results").disabled = get("label-stage").disabled || get("label-stage").value === "instant";
    if (get("label-stage").value === "instant") get("receive-results").checked = true;
    const controlText = {starting:"captureStarting",stopping:"captureSaving",completed:"captureComplete",error:"captureError"};
    get("record-state").textContent = current.current ? t(controlText[control?.state] ?? record?.state ?? "idle") : t("offline");
    get("capture-stop").disabled = get("stop").disabled;
    const next = incompatibleInput ? "recordCloseInput"
      : !get("headset_host").value.trim() ? "recordNeedHeadset"
      : !managed && !current.running ? "recordOpenCamera"
      : !managed && !current.video ? "recordWaitCamera"
      : !get("record-consent").checked ? "recordNeedConsent"
      : !get("person_id").value.trim() ? "recordNeedPerson"
      : guided && automatic && !(prepare >= 3 && prepare <= 30) ? "recordInvalidPrepare"
      : managed ? "captureSelfService" : "recordReady";
    get("record-continue").hidden=!current.current || !managed || active || pending || !state.continuation || state.selectedPreset==="continuation";
    get("record-continue").disabled=Boolean(state.busy);
    const loraCaptureDone = !active && !pending && !sealed && !state.presetPreview && Boolean(record?.guide?.preset_id?.startsWith("lora_")) && record?.guide?.phase === "finished" && ["completed", "idle", "stopped"].includes(control?.state ?? record?.state);
    get("lora-capture-done").hidden = !loraCaptureDone;
    get("lora-return-train").disabled = Boolean(state.busy) || state.stoppedByUser;
    get("record-next").textContent = (active || loraCaptureDone) ? "" : t(state.selectedPreset==="continuation" && state.continuation ? "guidePickThenStart" : current.current && control?.state==="completed" && record?.guide?.phase==="finished" ? "recordRefit" : next);
    if (sealed) {
      const finished = control.state==="completed" && record?.guide?.phase==="finished" && !record.guide.skipped_indices?.length;
      get("record-next").textContent = active || pending ? "" : t(!spent ? "sealedReady" : !record?.path ? "sealedNoArchive" : finished ? "sealedSaved" : "sealedInterrupted");
      get("consent-label").textContent = t("sealedConsent");
    }
    get("record-path").textContent = display(record?.directory ?? record?.path);
    get("record-error").hidden = !(record?.error || control?.error);
    get("record-error").textContent = record?.error || control?.error ? errorMessage(state.language, record?.error || control.error) : "";
    get("receive-results-warning").hidden = !active || !state.status?.stock?.error || isLoraPreset();
    get("receive-results-warning").textContent = t("receiveResultsWarning");
    const guide = record?.guide, step = guide?.current ?? guide?.step;
    const phase = guide?.phase === "review" ? "confirm" : guide?.phase;
    const auto = guide?.automatic === true;
    const prompt = auto && step ? `${t(guide.paused?"autoPaused":phase==="hold"?"autoHold":"autoPrepare")} ${step.title?.[state.language==="en"?"en":"zh"] ?? step.id}` :
      step && typeof step === "object" ? (step[phase]?.[state.language === "en" ? "en" : "zh"] ?? step.id) : step;
    get("guide").hidden = !active || !current.current || !prompt;
    const holdHelp = guide?.index+1 === guide?.total ? "autoFinalHoldHelp" : "autoHoldHelp";
    get("guide-step").textContent = prompt ?? ""; get("guide-hint").textContent = guide?.paused ? t("autoPausedHelp") : auto ? t(!guide.display_ready?"autoShowImage":phase==="hold"?holdHelp:"autoPrepareHelp") : t(phase==="hold"?"guideManualHold":phase==="confirm"?"guideManualReview":"guideManualPrepare");
    get("guide-countdown").hidden = !auto || guide?.paused || !guide?.display_ready;
    get("guide-countdown").textContent = `${Math.ceil(guide?.remaining_seconds ?? 0)} ${t("guideSeconds")}`;
    get("guide-pause").hidden = !active;
    get("guide-pause").disabled = Boolean(state.busy) || !current.current;
    get("guide-pause").textContent = t(guide?.paused?"guideResume":"guidePause");
    get("guide-progress").value = guide?.progress ?? 0;
    for (const [action, enabled] of [["ready", guide?.phase === "prepare"], ["finish", guide?.ready_to_finish], ["confirm", guide?.phase === "review"], ["skip", Boolean(step)]]) {
      get(`guide-${action}`).disabled = !active || !current.current || !enabled || guide?.paused || Boolean(state.busy);
      get(`guide-${action}`).hidden = !enabled || auto && action!=="skip";
    }
    const available = Boolean(speech && Utterance); get("voice-enabled").disabled = !available;
    get("voice-info").textContent = t(!available ? "voiceUnavailable" : get("voice-enabled").checked ? "voiceReady" : "voiceOff");
    const voiceKey = active && current.current && available && get("voice-enabled").checked && prompt ? `${record?.session_id}/${guide?.index}/${guide?.phase}/${prompt}/${state.language}` : null;
    if (voiceKey !== state.spoken) {
      speech?.cancel(); state.spoken = voiceKey;
      if (voiceKey) { const utterance = new Utterance(auto ? prompt : `${prompt}. ${get("guide-hint").textContent}`); utterance.lang = state.language === "en" ? "en-US" : "zh-CN"; speech.speak(utterance); }
    }
  }
  function referenceStep(current) {
    const external = current.current && state.status?.external_guide;
    if (external && (external.running || state.selectedPreset===external.case)) {
      const step = external.steps[external.index];
      return {following: external.running, external, step,
        id: external.running ? step.visual.demo_prompt_ids[0] : state.referenceSelected};
    }
    if (state.calib.active) {
      const step = currentCalibPreset().steps[state.calib.index];
      return {following: true, calib: true, step, id: step.demo_id,
        automatic: state.calib.automatic, phase: state.calib.phase, frame: `calib-${state.calib.index}-${state.calib.phase}`};
    }
    const record = state.status?.recording, active = current.current && ["recording", "collecting"].includes(record?.state) && (record?.guide?.current ?? record?.guide?.step);
    return {following: Boolean(active), step: active || null, id: active?.demo_id ?? active?.id ?? state.referenceSelected,
      automatic: record?.guide?.automatic, phase: record?.guide?.phase, frame:record?.guide?.frame};
  }
  function practicePoses() { return (state.reference?.poses ?? []).filter(item => !item.legacy_only); }
  function renderReference(current) {
    const poses = practicePoses(), guide = referenceStep(current);
    const pose = state.reference?.poses?.find(item => item.id === guide.id), hasImage = Boolean(pose?.front);
    const selector = get("reference-select"), language = state.language === "en" ? "en" : "zh";
    if (selector.children.length !== poses.length) {
      selector.replaceChildren();
      for (const item of poses) { const option = doc.createElement("option"); option.value = item.id; selector.append(option); }
    }
    for (const option of selector.children) {
      const item = poses.find(pose => pose.id === option.value);
      option.textContent = (item?.title?.[language] ?? option.value)+(item?.front ? "" : t("referenceTextOnly"));
    }
    selector.value = guide.id; selector.disabled = !poses.length || guide.following;
    const index = poses.findIndex(item => item.id === guide.id);
    get("reference-prev").disabled = guide.following || index <= 0;
    get("reference-next").disabled = guide.following || index < 0 || index >= poses.length-1;
    const external = guide.external;
    get("reference-mode").textContent = external?.running ? `${external.role} · ${external.index+1}/${external.steps.length} · ${t("visual"+external.phase)}` : external ? t("visualpractice") : t(guide.following ? "referenceFollowing" : "referencePractice");
    get("reference-pose").textContent = pose?.title?.[language] ?? guide.id;
    get("reference-instruction").textContent = external && guide.id === guide.step.visual.demo_prompt_ids[0] ? `${guide.step.text} ${guide.step.visual.note}` :
      guide.calib ? guide.step.instruction?.[language] ?? pose?.instruction?.[language] ?? "" :
      guide.following && guide.automatic ? guide.step.title?.[language] ?? "" : guide.following ? "" : pose?.instruction?.[language] ?? "";
    if (state.referencePose !== guide.id) { state.referencePose = guide.id; state.referenceAnimated = false; }
    const animated = external?.running ? !["hold", "done", "paused", "interrupted"].includes(external.phase) :
      guide.following ? guide.phase==="prepare" || MOVING_STEPS.has(guide.id) : state.referenceAnimated;
    const anchorId = external && guide.id === guide.step.visual.demo_prompt_ids[0] ? guide.step.visual.demo_prompt_ids[1] : null;
    const anchor = poses.find(item => item.id === anchorId)?.front ?? state.reference?.neutral;
    const key = `${guide.id}/${animated}/${pose?.front}/${pose?.profile}/${anchor}/${external?.frame ?? guide.frame ?? ""}`;
    get("reference-views").hidden = !hasImage || state.referenceImageError;
    get("reference-profile").hidden = !hasImage || !pose?.profile;
    if (key !== state.referenceKey) {
      state.referenceKey = key; state.referenceImageError = false;
      for (const id of ["reference-image", "reference-neutral-image", "reference-profile-image"]) get(id).removeAttribute("src");
      if (hasImage) {
        const asset = file => `./guide-reference/${encodeURIComponent(file)}`;
        get("reference-image").src = asset(animated && pose.animation ? pose.animation : pose.front);
        get("reference-neutral-image").src = asset(anchor);
        if (pose.profile) get("reference-profile-image").src = asset(pose.profile);
      }
      if ((external || guide.following) && state.page === "recording") get("pose-reference").scrollIntoView?.({block:"start"});
    }
    get("reference-neutral-caption").textContent = t(anchorId ? "referenceOpening" : "referenceNeutral");
    get("reference-image").setAttribute("alt", `${t("referenceTarget")}: ${pose?.title?.[language] ?? guide.id}`);
    get("reference-neutral-image").setAttribute("alt", t("referenceNeutral"));
    get("reference-profile-image").setAttribute("alt", `${t("referenceProfile")}: ${pose?.title?.[language] ?? guide.id}`);
    get("reference-views").hidden = !hasImage || state.referenceImageError;
    get("reference-profile").hidden = !hasImage || !pose?.profile;
    get("reference-play").hidden = !hasImage || !pose?.animation;
    get("reference-play").disabled = state.referenceImageError || Boolean(external?.running);
    get("reference-play").textContent = t(animated ? "referenceStill" : "referencePlay");
    get("reference-play").setAttribute("aria-pressed", String(animated));
    get("reference-message").textContent = guide.following && guide.automatic && !hasImage ? guide.step.title?.[language] ?? "" :
      !hasImage && pose?.unavailable_reason?.[language] ? pose.unavailable_reason[language] :
      t(state.referenceLoading ? "referenceLoading" : !state.reference ? "referenceMissing" : !hasImage ? "referencePoseMissing" : state.referenceImageError ? "referenceImageError" : "referenceHelp");
    const authored = pose?.provenance?.some(kind => kind === "original_tongue_mesh_with_authored_skin_binding_and_post_skinning_controls" || kind === "original_mouth_shift_deltas_with_authored_independent_lip_masks");
    get("reference-origin").textContent = hasImage ? t(authored ? "referenceAuthored" : "referenceOriginal") : "";
    get("reference-source").textContent = state.reference?.model ? `${state.reference.model.name} · ${state.reference.model.copyright}` : "";
  }
  function selectReference(id) {
    if (referenceStep(view()).following || !practicePoses().some(pose => pose.id === id)) return;
    state.referenceSelected = id; state.referenceAnimated = false; render();
  }
  async function loadReference() {
    try { const manifest = await requestJson(fetcher, "./guide-reference/manifest.json"); if (!state.destroyed) state.reference = manifest; }
    catch { if (!state.destroyed) state.reference = null; }
    finally { state.referenceLoading = false; if (!state.destroyed) render(); }
  }
  async function reportVisual() {
    const guideFresh = () => Boolean(state.online && state.status && state.guideAt > 0 && now() - state.guideAt <= 4000);
    if (state.visualReporting || state.destroyed || !view().current || !guideFresh()) return;
    const external = state.status?.external_guide;
    const record=state.status?.recording, owner=state.status?.capture_control?.viewer;
    const automatic=record?.guide?.automatic && record.state==="recording" && record.guide.step &&
      (!owner || owner===options.viewer);
    if (!(external && options.viewer) && !automatic) return;
    state.visualReporting = true;
    try {
      const current = referenceStep(view()), key = state.referenceKey;
      const snapGuideSession = record?.session_id, snapGuideFrame = record?.guide?.frame, snapGuidePhase = record?.guide?.phase;
      const snapExtFrame = external?.frame, snapExtIndex = external?.index;
      const images = ["reference-image", "reference-neutral-image", ...(get("reference-profile").hidden ? [] : ["reference-profile-image"])].map(get);
      const pose=state.reference?.poses?.find(p=>p.id===current.id), textOnly=Boolean(automatic && (!pose?.front || state.referenceImageError));
      const textTargetId = state.referenceImageError && get("reference-instruction").textContent ? "reference-instruction" : "reference-message";
      const rect = get(textOnly ? textTargetId : "reference-image").getBoundingClientRect?.();
      const height = doc.documentElement.clientHeight ?? Infinity;
      const inView = !rect || rect.height > 0 && (Math.min(rect.bottom,height)-Math.max(rect.top,0))/rect.height >= .8;
      let ready = (automatic ? current.id===(record.guide.step.demo_id ?? record.guide.step.id) : state.selectedPreset===external.case && current.id === current.step?.visual?.demo_prompt_ids?.[0]) && state.page === "recording" &&
        inView && (textOnly ? Boolean(get("reference-message").textContent || get("guide-step").textContent) :
          !state.referenceImageError && !get("reference-views").hidden && images.every(image => image.complete && image.naturalWidth > 0));
      if (ready && state.referencePaintedKey !== key) {
        const paint = options.paint ?? globalThis.requestAnimationFrame;
        await new Promise(resolve => paint(() => paint(resolve)));
        if (state.referenceKey === key) state.referencePaintedKey = key;
      }
      if (state.destroyed || !view().current || !guideFresh()) return;
      if (automatic) {
        const curRec = state.status?.recording;
        if (curRec?.session_id !== snapGuideSession || curRec?.guide?.frame !== snapGuideFrame || curRec?.guide?.phase !== snapGuidePhase) return;
      } else {
        const curExt = state.status?.external_guide;
        if (curExt?.frame !== snapExtFrame || curExt?.index !== snapExtIndex) return;
      }
      ready = ready && state.referencePaintedKey === key && state.referenceKey === key;
      const visible=!doc.hidden && state.page==="recording";
      await requestJson(fetcher, automatic?"/api/recording/display":"/api/display", automatic ?
        {session_id:record.session_id,frame:record.guide.frame,phase:record.guide.phase,visible,media_ready:ready,
          ...(owner ? {viewer:options.viewer} : {})} :
        {viewer:options.viewer,frame:external.frame,index:external.index,visible,media_ready:ready});
    } finally { state.visualReporting = false; }
  }
  function reviewImageUrl(sample) { return `/api/recording/image?session=${encodeURIComponent(state.reviews.session_id)}&sample=${encodeURIComponent(sample.sample_id)}`; }
  function revokeReviewFocusUrl() {
    state.reviewFocusGeneration++;
    if (state.reviewFocusUrl) {
      urls.revokeObjectURL(state.reviewFocusUrl);
      state.reviewFocusUrl = null;
    }
  }
  function revokeReviewUrls() {
    state.reviewGeneration++;
    revokeReviewFocusUrl();
    for (const url of state.reviewThumbUrls.values()) urls.revokeObjectURL(url);
    state.reviewThumbUrls.clear();
  }
  async function fetchReviewObjectUrl(url) {
    const response = await fetcher(url, {cache: "no-store"});
    if (!response.ok || response.status === 204) return null;
    const blob = await response.blob();
    return urls.createObjectURL(blob);
  }
  async function showReviewFocusImage(sample) {
    state.reviewFocus = sample;
    const focusImg = get("review-image");
    if (!tauriCore) {
      focusImg.src = reviewImageUrl(sample);
      focusImg.hidden = false;
      render();
      return;
    }
    revokeReviewFocusUrl();
    const focusGen = state.reviewFocusGeneration;
    focusImg.hidden = true;
    focusImg.removeAttribute("src");
    render();
    try {
      const objectUrl = await fetchReviewObjectUrl(reviewImageUrl(sample));
      if (!objectUrl) {
        if (focusGen === state.reviewFocusGeneration && !state.destroyed) {
          focusImg.hidden = true;
          focusImg.removeAttribute("src");
        }
        return;
      }
      if (focusGen !== state.reviewFocusGeneration || state.destroyed) {
        urls.revokeObjectURL(objectUrl);
        return;
      }
      state.reviewFocusUrl = objectUrl;
      focusImg.src = objectUrl;
      focusImg.hidden = false;
    } catch {
      if (focusGen === state.reviewFocusGeneration && !state.destroyed) {
        focusImg.hidden = true;
        focusImg.removeAttribute("src");
      }
    }
  }
  function renderReview(current) {
    const active = state.status?.recording?.state === "recording", available = Boolean(state.status?.recording?.path);
    if (state.reviews && state.reviews.session_id !== state.status?.recording?.session_id) {
      revokeReviewUrls();
      state.reviews = null; state.reviewFocus = null; state.reviewSelected.clear(); get("review-grid").replaceChildren();
      get("review-image").hidden = true; get("review-image").removeAttribute("src"); get("review-confirmed").checked = false;
    }
    get("review-load").disabled = !current.current || !available || active || Boolean(state.busy) || state.stoppedByUser;
    get("review-prev").disabled = get("review-load").disabled || !state.reviews || state.reviews.offset <= 0;
    get("review-next").disabled = get("review-load").disabled || !state.reviews || state.reviews.offset+state.reviews.samples.length >= state.reviews.total;
    get("review-select-page").disabled = !state.reviews?.samples.length || Boolean(state.busy) || state.stoppedByUser;
    get("review-proposal").disabled = !state.reviewFocus?.prompt_candidate || Boolean(state.busy) || state.stoppedByUser;
    get("review-apply").disabled = !current.current || active || !state.reviewSelected.size || !get("review-confirmed").checked || !get("reviewer").value.trim() || Boolean(state.busy) || state.stoppedByUser;
    get("review-count").textContent = state.reviews ? `${state.reviews.offset+1}–${state.reviews.offset+state.reviews.samples.length} / ${state.reviews.total} · ${state.reviewSelected.size} ${t("selected")}` : "";
    get("review-focus").textContent = state.reviewFocus ? `${state.reviewFocus.sample_id} · ${JSON.stringify(state.reviewFocus.prompt_candidate?.labels ?? {})}` : "";
    get("review-image").setAttribute("alt", t("reviewImage"));
    for (const image of get("review-grid").children) image.children[1]?.setAttribute("alt", t("reviewImage"));
  }
  async function loadReviews(offset = 0) {
    if (get("review-load").disabled) return;
    await control("working", async () => {
      const startGen = state.reviewGeneration;
      const result = await requestJson(fetcher, `/api/recording/review?offset=${offset}&limit=24&all=${get("review-all").checked}`);
      if (state.destroyed || state.page !== "recording" || startGen !== state.reviewGeneration) return;
      revokeReviewUrls();
      const reviewGen = state.reviewGeneration;
      state.reviews = result; state.reviewFocus = null; state.reviewSelected.clear(); get("review-grid").replaceChildren();
      get("review-image").hidden = true; get("review-image").removeAttribute("src");
      get("review-confirmed").checked = false;
      const thumbTasks = [];
      for (const sample of result.samples) {
        const wrapper = doc.createElement("label"), checkbox = doc.createElement("input"), image = doc.createElement("img"), text = doc.createElement("span");
        checkbox.type = "checkbox";
        const imgUrl = reviewImageUrl(sample);
        if (!tauriCore) image.src = imgUrl;
        image.setAttribute("alt", t("reviewImage")); text.textContent = sample.sample_id;
        checkbox.addEventListener("change", () => { if (checkbox.checked) state.reviewSelected.add(sample.sample_id); else state.reviewSelected.delete(sample.sample_id); render(); });
        image.addEventListener("click", () => showReviewFocusImage(sample));
        wrapper.append(checkbox, image, text); get("review-grid").append(wrapper);
        if (tauriCore) {
          thumbTasks.push((async () => {
            try {
              const objectUrl = await fetchReviewObjectUrl(imgUrl);
              if (!objectUrl) return;
              if (reviewGen !== state.reviewGeneration || state.destroyed || state.page !== "recording") {
                urls.revokeObjectURL(objectUrl);
                return;
              }
              state.reviewThumbUrls.set(sample.sample_id, objectUrl);
              image.src = objectUrl;
            } catch {}
          })());
        }
      }
      if (thumbTasks.length) await Promise.all(thumbTasks);
    });
  }
  async function applyReview() {
    if (get("review-apply").disabled) return;
    await control("working", async () => {
      const targets = JSON.parse(get("review-targets").value);
      await requestJson(fetcher, "/api/recording/review", {session_id: state.reviews.session_id, sample_ids: [...state.reviewSelected], targets,
        confirmed: get("review-confirmed").checked, reviewer: get("reviewer").value.trim(), observation: get("observation").value});
      get("review-confirmed").checked = false;
    });
  }
  function renderUpdateBanner() {
    get("check-update").textContent = t(state.checkingUpdate ? "checkingUpdate" : "checkUpdate");
    get("check-update").disabled = state.checkingUpdate || state.stoppedByUser;
    const banner = get("update-banner"), info = state.updateInfo;
    const show = Boolean(info && !state.updateDismissed && (info.update_available || state.updateManual));
    banner.hidden = !show;
    if (!show) return;
    const notesEl = get("update-notes"), linksEl = get("update-links");
    if (info.error) {
      get("update-message").textContent = `${t("updateFailed")} ${info.error}`;
      if (state.updateKey !== "error") {
        state.updateKey = "error";
        notesEl.hidden = true;
        notesEl.replaceChildren();
        linksEl.replaceChildren();
      }
      return;
    }
    const addLink = (href, labelKey, primary = false) => {
      if (!isSafeExternalUrl(href)) return;
      const safeHref = href.trim();
      const link = doc.createElement("a");
      link.setAttribute("href", safeHref);
      link.setAttribute("target", "_blank");
      link.setAttribute("rel", "noopener noreferrer");
      if (primary) link.setAttribute("class", "primary-link");
      link.textContent = t(labelKey);
      wireExternalLink(link, safeHref);
      linksEl.append(link);
    };
    if (info.update_available) {
      get("update-message").textContent = `${t("updateAvailable")} v${info.latest_version} (${t("updateCurrent")}: v${info.current_version})`;
      const key = JSON.stringify(["available", state.language, info.latest_version, info.notes, info.installer_url, info.portable_url, info.module_url, info.release_url]);
      if (key !== state.updateKey) {
        state.updateKey = key;
        notesEl.replaceChildren();
        for (const line of info.notes ?? []) {
          const li = doc.createElement("li");
          li.textContent = line;
          notesEl.append(li);
        }
        notesEl.hidden = !(info.notes?.length);
        linksEl.replaceChildren();
        addLink(info.installer_url, "downloadInstaller", true);
        addLink(info.portable_url, "downloadPortable");
        addLink(info.module_url, "downloadModule");
        addLink(info.release_url, "openReleasePage");
      }
      return;
    }
    get("update-message").textContent = `${t("updateUpToDate")} v${info.current_version}`;
    const key = JSON.stringify(["uptodate", state.language, info.release_url]);
    if (key !== state.updateKey) {
      state.updateKey = key;
      notesEl.hidden = true;
      notesEl.replaceChildren();
      linksEl.replaceChildren();
      addLink(info.release_url, "openReleasePage");
    }
  }
  function render() {
    const current = view(); doc.documentElement.lang = state.language; doc.title = t("title");
    for (const [id, key] of Object.entries(LABELS)) get(id).textContent = t(key);
    get("language").value = state.language; get("language").setAttribute("aria-label", t("language")); get("preview").setAttribute("alt", t("previewAlt"));
    get("status").textContent = state.stoppedByUser ? t("serviceStopped") :
      t(state.busy || (!state.config && !state.pollError ? "loading" : current.key === "running" && state.status?.source_mode === "replay" ? "replaying" : current.key));
    get("status").setAttribute("data-state", state.stoppedByUser ? "offline" : current.key);
    const versionText = state.status?.version ? `v${state.status.version}` : "";
    get("version-badge").textContent = versionText;
    get("version-badge").hidden = !versionText;
    get("camera-panel").setAttribute("data-live", String(current.video));
    get("service-state").textContent = t(current.current && !state.stoppedByUser ? "serviceOnline" : "serviceOffline");
    get("service-state").setAttribute("data-online", String(current.current && !state.stoppedByUser));
    const dlBusy = state.downloadingDefault;
    const loraBusy = Boolean(state.lora.busyAction);
    const loraRunning = state.status?.personal_lora?.running === true;
    get("start").disabled = !state.config || !current.current || Boolean(state.busy) || dlBusy || loraBusy || loraRunning || current.running || state.stoppedByUser;
    get("preview-open").disabled = get("start").disabled;
    get("capture").disabled = get("start").disabled;
    get("stop").disabled = Boolean(state.busy) || loraBusy || !current.running || state.stoppedByUser; get("replay").disabled = get("start").disabled;
    get("start").hidden = current.running; get("preview-open").hidden = current.running; get("stop").hidden = !current.running;
    get("capture").hidden = current.running; get("capture-stop").hidden = !current.running;
    const captureOnlyRunning = current.running && state.status?.capture_only === true;
    const fullTrackingRunning = current.running && !captureOnlyRunning;
    const captureIdentityVerified = Boolean(state.status?.active_target?.session_id && state.status?.active_target?.service_generation);
    get("preview-camera").disabled = Boolean(state.busy) || !state.config || state.stoppedByUser || fullTrackingRunning || (captureOnlyRunning && !captureIdentityVerified) || state.page === "recording" || state.calib.active || state.calib.starting || loraBusy || loraRunning;
    if (!state.busy) {
      if (fullTrackingRunning) get("preview-camera").value = "mouth";
      else if (captureOnlyRunning && state.status?.active_camera) get("preview-camera").value = state.status.active_camera;
      else get("preview-camera").value = state.draftCamera ?? state.config?.preview_camera ?? "mouth";
    }
    get("save").disabled = !state.config || Boolean(state.busy) || dlBusy || loraBusy || !state.dirty || state.stoppedByUser;
    get("discard-settings").hidden = !state.dirty || !state.config || state.stoppedByUser;
    get("discard-settings").disabled = Boolean(state.busy) || dlBusy || loraBusy;
    const trainingPageAvailable = state.status?.personal_lora?.available === true || state.status?.training?.available !== false;
    get("nav-training").hidden = !trainingPageAvailable;
    if (!trainingPageAvailable && state.page === "training") {
      state.page = "tracking";
      if (navigation && navigation.location.hash !== "#/tracking") navigation.location.hash = "#/tracking";
    }
    for (const id of [...TEXT_FIELDS, ...NUMBER_FIELDS, ...CHECK_FIELDS]) get(id).disabled = Boolean(state.busy) || !state.config || state.stoppedByUser;
    get("inference_fps_slider").disabled = get("inference_fps").disabled;
    if (!get("filter_enabled").checked) for (const id of FILTER_NUMBER_FIELDS) get(id).disabled = true;
    const devChoice = get("device").value;
    if (devChoice !== "auto" && devChoice !== "dml") get("gpu_device_id").disabled = true;
    if (devChoice !== "auto" && devChoice !== "cpu") get("cpu_threads").disabled = true;
    syncInferenceFpsSlider();
    get("quit-service").disabled = Boolean(state.busy) || loraBusy || Boolean(state.status?.read_only) || state.stoppedByUser;
    get("config-state").textContent = state.config ? t(state.dirty ? "unsaved" : "saved") : "";
    const target = activeTarget();
    const shownCam = (captureOnlyRunning && state.status?.active_camera)
      ? state.status.active_camera
      : (state.page === "recording" || fullTrackingRunning)
        ? "mouth"
        : (state.draftCamera ?? state.config?.preview_camera ?? "mouth");
    get("camera-stream-url").textContent = target.host ? `http://${target.host}:${activeCameraPort(shownCam, target)}/stream.mjpg` : "";
    renderGpuAdapters();
    renderConnection(current); renderPages(); renderUpdateBanner();
    const error = state.error || state.pollError || state.status?.last_error;
    get("error").hidden = state.stoppedByUser || (!error && !state.errorKey); get("error").textContent = state.errorKey ? t(state.errorKey) : error ? errorMessage(state.language, error) : "";
    const relayEyeErrors = ["eye_left", "eye_right"].map(k => state.status?.cymple_relay?.eyes?.[k]?.error).filter(Boolean);
    const technicalParts = [...new Set([error, state.calib.error, state.lora.error, state.status?.personal_lora?.error, state.discoveryError, state.relayError, state.status?.cymple_relay?.error, ...relayEyeErrors, state.status?.recording?.error, state.status?.training?.error, state.status?.model?.personal_head?.recovery_warning].filter(Boolean))];
    get("technical-error").textContent = technicalParts.join("\n\n") || "—";
    get("migration").hidden = !state.status?.legacy_configuration_available;
    const owner = `${state.status?.source?.session_id}/${state.status?.output_session_id}`;
    if (owner !== state.previewOwner) { state.previewError = false; clearPreview(); state.previewOwner = owner; }
    if (!current.running) state.previewError = false;
    if (!current.video || state.busy || !get("preview-enabled").checked || state.stoppedByUser) clearPreview();
    get("placeholder").textContent = t(!get("preview-enabled").checked ? "previewOff" : state.previewError ? "previewError" : "noVideo");
    renderDiagnostics(current, technicalParts);
    const replay = state.status?.replay; get("replay-info").textContent = replay?.path ? `${replay.path} · ${display(replay.position)} / ${display(replay.total)} ${t("frames")}${replay.finished ? ` · ${t("replayDone")}` : ""}` : t("replayReady");
    const focused=state.page==="recording" && ((state.status?.recording?.state==="recording" && state.status?.recording?.guide?.step) || state.calib.active);
    doc.documentElement.setAttribute?.("data-guiding",String(Boolean(focused)));
    renderCapturePlan(current); renderRecord(current); renderReference(current); renderTraining(current); renderReview(current); renderCympleRelay(current);
    if(state.status?.managed_capture && state.page==="recording" && !isCalibPreset()) {
      get("page-intro").textContent=t(state.status.capture_control?.sealed_c ? "sealedReady" : "captureSelfService");
    }
    const sealed = state.status?.capture_control?.sealed_c;
    get("review").hidden = Boolean(sealed) || isCalibPreset() || isLoraPreset();
    if (sealed) {
      for (const id of ["start", "preview-open", "preview-camera", "replay", "train-start", "train-cancel", "model-browse", "default-download"]) get(id).disabled = true;
      if (state.status.capture_control.state!=="idle") for (const id of ["capture", "save", "discover", "headset-select"]) get(id).disabled = true;
    }
    const capturePending = ["starting", "recording", "stopping"].includes(state.status?.capture_control?.state);
    if (capturePending) {
      for (const id of [...TEXT_FIELDS, ...NUMBER_FIELDS, ...CHECK_FIELDS, "start", "preview-open", "preview-camera", "capture", "replay", "save", "discover", "headset-select", "model-browse", "default-download"])
        get(id).disabled = true;
    }
    if (state.status?.read_only) {
      get("status").textContent = t("visualReadonly");
      get("page-intro").textContent = t("visualReadonly");
      get("record-next").textContent = t("visualReadonly");
      for (const id of [...TEXT_FIELDS, ...NUMBER_FIELDS, ...CHECK_FIELDS, "start", "preview-open", "preview-camera", "stop", "save",
        "capture", "capture-stop", "replay", "discover", "model-browse", "default-download", "headset-select",
        "record-start", "record-stop", "record-cancel", "train-start", "train-cancel", "voice-enabled"]) get(id).disabled = true;
    }
    renderRouting(current);
    if (isExpressionMonitorLive() && state.exprTimer == null && !state.exprPromise) {
      scheduleExpressions(EXPRESSION_POLL_MS);
    }
  }
  function channelOrigin(snap, snapValid, name, activeSources) {
    let route = "model";
    if (Object.hasOwn(AGGREGATE_CHILDREN_MAP, name)) {
      const kids = AGGREGATE_CHILDREN_MAP[name];
      route = kids.some(k => activeSources[k] === "off") ? "off" :
        kids.every(k => activeSources[k] === "stock") ? "stock" : "model";
    } else if (Object.hasOwn(activeSources, name)) {
      route = activeSources[name];
    }
    if (route === "off") return {origin: "off", key: "originOff"};
    if (snapValid && snap?.prediction?.native_channels?.includes(name)) return {origin: "native", key: "originNativeLive"};
    if (route === "stock") {
      if (snapValid && channelValue(snap, name, true) != null) return {origin: "fallback", key: "originModelFallback"};
      return {origin: "stock-idle", key: "originStockIdle"};
    }
    if (snap?.model?.trained_channels && !snap.model.capture_only && !snap.model.trained_channels.includes(name)) {
      return {origin: "untrained", key: "originUntrained"};
    }
    return {origin: "model", key: "originModel"};
  }
  function renderExpressionPanel(current) {
    makeRows();
    if (!current.current || !current.running) {
      state.exprFrozen = false;
      state.frozenSnapshot = null;
    }
    const snap = state.exprFrozen && state.frozenSnapshot ? state.frozenSnapshot.status : state.status;
    const snapValid = state.exprFrozen && state.frozenSnapshot ? state.frozenSnapshot.valid : (current.valid && !state.busy);
    const activeSources = snap?.config ?
      resolveChannelSources(snap.config.mouth_mode, snap.config.hybrid_channels, snap.config.channel_sources) :
      (state.channelSources ?? MOUTH_PRESETS.curated);
    const channels = state.status?.contract?.channels ?? DEFAULT_DIAG_CHANNELS;
    const uniqueChannels = [...new Set(channels)];
    const pinnedSet = new Set(state.pinnedChannels);

    for (const entry of rows.values()) {
      const value = channelValue(snap, entry.name, snapValid);
      const info = channelOrigin(snap, snapValid, entry.name, activeSources);
      const active = value != null && value >= 0.02;
      const text = value == null ? "—" : value.toFixed(3);
      if (entry.output.textContent !== text) {
        entry.output.textContent = text;
        entry.output.setAttribute("aria-label", `${entry.name}: ${text}`);
      }
      entry.bar.value = value ?? 0;
      entry.bar.hidden = value == null;
      const titleText = entry.meta?.label?.[state.language] ?? entry.meta?.label?.en ?? entry.name;
      if (entry.titleEl.textContent !== titleText) entry.titleEl.textContent = titleText;
      const originText = t(info.key);
      if (entry.originEl.textContent !== originText) entry.originEl.textContent = originText;
      entry.originEl.setAttribute("data-origin", info.origin);
      const isPinned = pinnedSet.has(entry.name);
      if (entry.pinBtn) {
        entry.pinBtn.setAttribute("aria-pressed", String(isPinned));
        const pinLabel = t(isPinned ? "exprPinRemove" : "exprPinAdd");
        entry.pinBtn.setAttribute("title", pinLabel);
        entry.pinBtn.setAttribute("aria-label", `${pinLabel}: ${entry.name}`);
      }
      const host = entry.kind === "spot" ? entry.cardEl : entry.cellEl;
      host.setAttribute("data-active", String(active));
      host.setAttribute("data-origin", info.origin);
      host.setAttribute("data-pinned", String(isPinned));
      if (entry.compare) {
        entry.compare.wrap.hidden = !state.exprCompare;
        if (state.exprCompare) {
          const hasNativeSlot = !PURE_EXTENDED_SET.has(entry.name);
          const mergedParent = STOCK_AGGREGATE_PARENTS[entry.name] ?? null;
          const nativeVal = hasNativeSlot ? stockChannelValue(snap, entry.name, snapValid) : null;
          const modelVal = modelChannelValue(snap, entry.name, snapValid);
          const nativeSelected = info.origin === "native";
          const modelSelected = info.origin === "model" || info.origin === "fallback";
          const updateCmp = (slot, labelKey, val, selected, tooltip = "") => {
            const lbl = t(labelKey);
            if (slot.labelEl.textContent !== lbl) slot.labelEl.textContent = lbl;
            if (tooltip) slot.labelEl.setAttribute("title", tooltip);
            else slot.labelEl.removeAttribute("title");
            const valText = val == null ? "—" : val.toFixed(3);
            if (slot.valEl.textContent !== valText) slot.valEl.textContent = valText;
            slot.bar.value = val ?? 0;
            slot.bar.hidden = val == null;
            slot.item.setAttribute("data-selected", String(selected));
            slot.item.setAttribute("data-available", String(val != null));
            slot.item.setAttribute("data-active", String(val != null && val >= 0.02));
          };
          entry.compare.wrap.setAttribute("data-single", String(!hasNativeSlot));
          entry.compare.native.item.hidden = !hasNativeSlot;
          if (hasNativeSlot) {
            updateCmp(
              entry.compare.native,
              mergedParent ? "exprCompareNativeMerged" : "exprCompareNative",
              nativeVal,
              nativeSelected,
              mergedParent ? `${entry.name} ← ${mergedParent}` : "",
            );
          }
          updateCmp(entry.compare.model, "exprCompareModel", modelVal, modelSelected);
        }
      }
    }

    const isDefaultPins = state.pinnedChannels.length === PRIMARY_CHANNELS.length &&
      state.pinnedChannels.every((name, idx) => name === PRIMARY_CHANNELS[idx]);
    get("outputs").hidden = state.pinnedChannels.length === 0;
    get("expr-pins-empty").hidden = state.pinnedChannels.length > 0;
    get("expr-pins-clear").hidden = state.pinnedChannels.length === 0;
    get("expr-pins-reset").hidden = isDefaultPins;

    let validCount = 0, activeCount = 0, nativeLiveCount = 0, modelActiveCount = 0;
    for (const name of uniqueChannels) {
      const value = channelValue(snap, name, snapValid);
      const info = channelOrigin(snap, snapValid, name, activeSources);
      if (value != null) {
        validCount++;
        if (value >= 0.02) activeCount++;
        if (info.origin === "native") nativeLiveCount++;
        else if (info.origin === "model" || info.origin === "fallback") modelActiveCount++;
      }
    }

    const freezeBtn = get("expr-freeze");
    freezeBtn.disabled = !current.valid && !state.exprFrozen;
    freezeBtn.textContent = t(state.exprFrozen ? "exprResume" : "exprFreeze");
    freezeBtn.setAttribute("aria-pressed", String(state.exprFrozen));
    get("expr-live-pill").textContent = t(state.exprFrozen ? "exprFrozen" : current.valid ? "exprLive" : current.running ? "exprWaiting" : "exprIdle");
    get("expr-live-pill").setAttribute("data-state", state.exprFrozen ? "frozen" : current.valid ? "running" : current.running ? "connecting" : "stopped");
    get("expr-active-summary").textContent = `${t("exprStatActive")} ${activeCount} · ${t("exprStatValid")} ${validCount}/${uniqueChannels.length}`;
    get("expr-source-summary").textContent = `${t("exprStatNative")} ${nativeLiveCount} · ${t("exprStatModel")} ${modelActiveCount}`;
    get("support-info").textContent = `${t("supported")}: ${(snap ?? state.status)?.model?.trained_channels?.length ?? 0} / 50`;

    get("diag-expr-badge").textContent = state.exprFrozen ? t("exprFrozen") : current.valid ? `${activeCount} / ${validCount}` : t("connStatusIdle");
    get("diag-expr-badge").setAttribute("data-live", String(current.valid && !state.exprFrozen));

    get("expr-compare-toggle").setAttribute("aria-pressed", String(state.exprCompare));
    get("expr-compare-toggle").setAttribute("class", `filter-chip${state.exprCompare ? " active" : ""}`);
    get("expr-active-only").setAttribute("aria-pressed", String(state.exprActiveOnly));
    get("expr-active-only").setAttribute("class", `filter-chip${state.exprActiveOnly ? " active" : ""}`);
    for (const [id, srcKey] of [["expr-src-all", "all"], ["expr-src-native", "native"], ["expr-src-model", "model"]]) {
      const selected = state.exprSourceFilter === srcKey;
      get(id).setAttribute("aria-pressed", String(selected));
      get(id).setAttribute("class", `filter-chip${selected ? " active" : ""}`);
    }
    get("expr-search").setAttribute("placeholder", t("exprSearchPlaceholder"));
    get("expr-search").value = state.exprQuery;
    for (const [regionId, {btn, labelKey}] of exprRegionBtns) {
      const selected = state.exprRegion === regionId;
      btn.textContent = t(labelKey);
      btn.setAttribute("aria-pressed", String(selected));
      btn.setAttribute("class", `expr-region-btn${selected ? " active" : ""}`);
    }

    const query = state.exprQuery.trim().toLowerCase();
    let visibleGroups = 0;
    for (const g of exprGroups) {
      g.titleEl.textContent = g.group.title?.[state.language] ?? g.group.title?.en ?? t(g.group.shortKey);
      const regionMatch = state.exprRegion === "all" || state.exprRegion === g.group.id;
      let groupActive = 0, visibleInGroup = 0;
      for (const cell of g.cells) {
        const value = channelValue(snap, cell.name, snapValid);
        const info = channelOrigin(snap, snapValid, cell.name, activeSources);
        const isActive = value != null && value >= 0.02;
        if (isActive) groupActive++;
        const matchesActive = !state.exprActiveOnly || isActive;
        const matchesSource = state.exprSourceFilter === "all" ||
          (state.exprSourceFilter === "native" && (info.origin === "native" || info.origin === "stock-idle" || info.origin === "fallback")) ||
          (state.exprSourceFilter === "model" && info.origin === "model");
        const meta = cell.meta;
        const matchesQuery = !query || cell.name.toLowerCase().includes(query) ||
          (meta?.parent && meta.parent.toLowerCase().includes(query)) ||
          (meta?.label?.en && meta.label.en.toLowerCase().includes(query)) ||
          (meta?.label?.["zh-CN"] && meta.label["zh-CN"].toLowerCase().includes(query));
        const showCell = regionMatch && matchesActive && matchesSource && matchesQuery;
        cell.cellEl.hidden = !showCell;
        if (showCell) visibleInGroup++;
      }
      g.badgeEl.textContent = `${t("exprStatActive")} ${groupActive} / ${g.cells.length}`;
      g.groupEl.hidden = visibleInGroup === 0;
      if (visibleInGroup > 0) visibleGroups++;
    }
    get("expr-empty").hidden = visibleGroups > 0;
  }
  function renderDiagnostics(current, technicalParts) {
    const showExpr = state.diagView !== "connection";
    get("expression-diagnostics").hidden = !showExpr;
    get("diagnostics").hidden = showExpr;
    get("diag-tab-expressions").setAttribute("aria-selected", String(showExpr));
    get("diag-tab-expressions").setAttribute("class", `diag-tab${showExpr ? " active" : ""}`);
    get("diag-tab-connection").setAttribute("aria-selected", String(!showExpr));
    get("diag-tab-connection").setAttribute("class", `diag-tab${!showExpr ? " active" : ""}`);
    renderExpressionPanel(current);

    const identity = value => typeof value === "number" && !Number.isSafeInteger(value) ? t("unsafeInteger") : display(value);
    const source = state.status?.source ?? {}, result = state.status?.prediction_source ?? {}, m = current.current ? state.status?.metrics ?? {} : {};
    get("source-info").textContent = `${identity(source.session_id)} / ${identity(source.source_seq)}`;
    get("result-info").textContent = `${identity(result.session_id)} / ${identity(result.source_seq)}`;
    get("raw-identity").textContent = identity(source.raw_identity);
    get("time-mouth").textContent = identity(source.mouth_sensor_ns);
    const devName = display(state.status?.device);
    const activeGpuId = state.status?.active_gpu_device_id;
    const activeGpu = (state.status?.gpu_adapters ?? []).find(a => a.id === activeGpuId);
    const activeThreads = state.status?.active_cpu_threads;
    const hwSuffix = state.status?.device === "dml" && activeGpu
      ? ` · #${activeGpu.id} ${activeGpu.name}`
      : state.status?.device === "dml" && activeGpuId != null
      ? ` · GPU #${activeGpuId}`
      : state.status?.device === "cpu" && activeThreads > 0
      ? ` · ${activeThreads}T`
      : "";
    get("engine-info").textContent = `${display(state.status?.engine)} / ${devName}${hwSuffix}`;
    get("provider-info").textContent = state.status?.model?.providers?.join(" → ") || "—";
    get("fallback-info").textContent = state.status?.model?.fallbacks?.map(x => `${x.engine}/${x.device}: ${x.error}`).join("\n") || t("noFallback");
    get("source-age").textContent = `${fixed(m.source_age_ms)} ms`;
    get("receive-age").textContent = `${fixed(m.receive_age_ms)} ms`;
    const inferHz = m.inferred_fps ?? m.inference_hz;
    const outHz = m.output_fps ?? m.inference_hz;
    get("rates").textContent = `${fixed(m.received_hz)} / ${fixed(inferHz)} / ${fixed(outHz)} Hz`;
    get("drops").textContent = `${display(m.source_gaps)} / ${display(m.pending_dropped)}`;
    get("queue").textContent = `${display(m.queue_depth)} / ${fixed(m.queue_ms)} ms`;
    get("inference-time").textContent = percentile(m.latency_ms?.predict_ms);
    get("latency").textContent = percentile(m.latency_ms?.source_copy_to_result_ms);
    const liveStock = state.status?.live_stock;
    get("live-stock-info").textContent = !liveStock?.wanted ? t("liveStockOff") :
      liveStock.fresh ? `${t("liveStockFresh")} (${fixed(liveStock.age_ms)} ms)` :
      liveStock.error ? `${t("liveStockWaiting")} · ${liveStock.error}` : t("liveStockWaiting");
    const stock = state.status?.stock;
    const association = stock?.associated > 0 ? "associationExact" : stock?.records > 0 ? "associationUnverified" : "associationWaiting";
    get("stock-info").textContent = `${t(association)} · ${JSON.stringify(stock ?? null)}`;
    get("snapshot-state").textContent = t(current.current ? "snapshot" : "expiredSnapshot");
    get("conn-error-card").setAttribute("data-has-error", String(technicalParts.length > 0));
    get("diag-conn-badge").setAttribute("data-alert", String(technicalParts.length > 0));
    get("diag-conn-badge").setAttribute("data-live", String(technicalParts.length === 0 && current.current && current.running && current.video));
    get("diag-conn-badge").textContent = technicalParts.length > 0 ? `${t("connStatusAlert")} (${technicalParts.length})` :
      current.current && current.running && current.video ? `${fixed(outHz)} Hz` :
      t(current.current ? "connStatusIdle" : "offline");
  }
  function renderRouting(current) {
    makeMorphControls();
    const capturePending = ["starting", "recording", "stopping"].includes(state.status?.capture_control?.state);
    const routingDisabled = Boolean(state.busy) || !state.config || Boolean(state.status?.read_only) || capturePending;
    const sources = state.channelSources ?? MOUTH_PRESETS.curated;
    const activePreset = matchingPreset(sources);
    const presetStateKey = {curated: "presetStateCurated", hybrid: "presetStateHybrid", model_only: "presetStateModel", custom: "presetStateCustom"}[activePreset];
    get("routing-preset-badge").textContent = t(presetStateKey);
    get("routing-preset-badge").setAttribute("data-preset", activePreset);
    for (const [id, mode] of [["preset-curated", "curated"], ["preset-hybrid", "hybrid"], ["preset-model-only", "model_only"]]) {
      const selected = activePreset === mode;
      get(id).disabled = routingDisabled;
      get(id).setAttribute("aria-pressed", String(selected));
      get(id).setAttribute("class", `preset-card${selected ? " active" : ""}`);
    }
    for (const [id, filterKey] of [["filter-all", "all"], ["filter-stock", "stock"], ["filter-model", "model"], ["filter-limited", "limited"]]) {
      const selected = state.channelFilter === filterKey;
      get(id).setAttribute("aria-pressed", String(selected));
      get(id).setAttribute("class", `filter-chip${selected ? " active" : ""}`);
    }
    get("channel-search").setAttribute("placeholder", t("channelSearchPlaceholder"));
    get("channel-search").value = state.channelQuery;
    const query = state.channelQuery.trim().toLowerCase();
    const tagKey = {merged: "tagMerged", missing: "tagMissing"};
    let stockCount = 0, modelCount = 0, offCount = 0;
    for (const g of morphGroups) {
      g.titleEl.textContent = g.group.title[state.language] ?? g.group.title.en;
      if (g.allStockBtn) {
        g.allStockBtn.textContent = t("groupAllStock");
        g.allStockBtn.disabled = routingDisabled;
      }
      g.allModelBtn.textContent = t("groupAllModel");
      g.allModelBtn.disabled = routingDisabled;
      let groupStock = 0, visibleInGroup = 0;
      for (const entry of g.items) {
        const {item, rowEl, titleSpan, tagEl, seg, buttons} = entry;
        const chosen = sources[item.name] ?? "model";
        if (chosen === "stock") { stockCount++; groupStock++; }
        else if (chosen === "off") offCount++;
        else modelCount++;
        const label = item.label[state.language] ?? item.label.en;
        titleSpan.textContent = label;
        if (tagEl && item.tag) tagEl.textContent = t(tagKey[item.tag]);
        seg.setAttribute("aria-label", label);
        for (const [choice, btn] of Object.entries(buttons)) {
          const active = chosen === choice;
          btn.disabled = routingDisabled;
          btn.textContent = t(choice === "stock" ? "sourceStock" : choice === "off" ? "sourceOff" : "sourceModel");
          btn.setAttribute("aria-pressed", String(active));
          btn.setAttribute("class", `source-btn${active ? " active" : ""}`);
        }
        const matchesFilter = state.channelFilter === "all" ||
          (state.channelFilter === "stock" && chosen === "stock") ||
          (state.channelFilter === "model" && chosen === "model") ||
          (state.channelFilter === "limited" && (item.tag === "missing" || item.tag === "merged"));
        const matchesQuery = !query || item.name.toLowerCase().includes(query) ||
          (item.parent && item.parent.toLowerCase().includes(query)) ||
          item.label.en.toLowerCase().includes(query) ||
          item.label["zh-CN"].toLowerCase().includes(query);
        const show = matchesFilter && matchesQuery;
        rowEl.hidden = !show;
        if (show) visibleInGroup++;
      }
      g.countEl.textContent = `${t("hybridSummaryNative")} ${groupStock} / ${g.items.length}`;
      g.section.hidden = visibleInGroup === 0;
    }
    const summaryParts = [`${t("hybridSummaryNative")} ${stockCount}`, `${t("hybridSummaryModel")} ${modelCount}`];
    if (offCount > 0) summaryParts.push(`${t("hybridSummaryOff")} ${offCount}`);
    get("hybrid-channels-summary").textContent = summaryParts.join(" · ");
    const showLiveHint = stockCount > 0 && current.running && !state.status?.capture_only && state.status?.source_mode === "live";
    get("hybrid-live-hint").hidden = !showLiveHint;
    if (showLiveHint) get("hybrid-live-hint").textContent = t(state.status?.live_stock?.fresh ? "hybridStockFresh" : "hybridStockWaiting");
    const liveAppliedOutputOff = Boolean(state.config) && state.config.output_enabled === false && !state.status?.capture_control?.sealed_c;
    const liveAppliedStockMissing = current.running && !state.status?.capture_only && state.status?.source_mode === "live" && Boolean(state.status?.live_stock?.wanted) && !state.status?.live_stock?.fresh;
    const loraRunning = state.status?.personal_lora?.running === true;
    const trackingNoticeText = loraRunning ? t("loraRunningTrackingNotice") : liveAppliedOutputOff ? t("trackingVrcftOff") : liveAppliedStockMissing ? t("hybridStockWaiting") : "";
    get("tracking-notice").hidden = !trackingNoticeText;
    get("tracking-notice").textContent = trackingNoticeText;
  }
  function renderGpuAdapters() {
    const selector = get("gpu_device_id");
    if (!selector) return;
    const adapters = Array.isArray(state.status?.gpu_adapters) ? state.status.gpu_adapters : [];
    const currentValue = selector.value !== "" ? String(selector.value) : String(state.config?.gpu_device_id ?? -1);
    const key = JSON.stringify([state.language, adapters, currentValue]);
    if (key === state.gpuAdaptersKey) return;
    state.gpuAdaptersKey = key;
    selector.replaceChildren();
    const add = (value, text) => {
      const option = doc.createElement("option");
      option.value = String(value);
      option.textContent = text;
      selector.append(option);
    };
    add(-1, t("gpuDeviceAuto"));
    for (const adapter of adapters) {
      const tag = adapter.is_software ? t("gpuSoftwareTag") : adapter.is_integrated ? t("gpuIntegratedTag") : t("gpuDiscreteTag");
      const vram = adapter.vram_mb > 0 ? `, ${(adapter.vram_mb / 1024).toFixed(1)} GB` : "";
      add(adapter.id, `#${adapter.id} · ${adapter.name} (${tag}${vram})`);
    }
    const known = new Set(["-1", ...adapters.map(a => String(a.id))]);
    if (currentValue !== "" && !known.has(currentValue)) {
      add(currentValue, `GPU #${currentValue}`);
    }
    selector.value = currentValue;
  }
  function syncInferenceFpsSlider() {
    const raw = get("inference_fps").value;
    const n = Number(raw);
    const slider = get("inference_fps_slider");
    const unit = get("inference-fps-unit");
    if (raw !== "" && n === 0) {
      slider.value = "90";
      unit.textContent = t("inferFpsUncappedTag");
    } else if (Number.isFinite(n) && n > 0) {
      slider.value = String(Math.min(90, Math.max(15, Math.round(n))));
      unit.textContent = "fps";
    } else {
      unit.textContent = "fps";
    }
  }
  function activeTarget() {
    const manualHost = get("headset_host").value.trim();
    const formMouth = Number(get("headset_port").value) || 45681;
    const formLeft = Number(get("eye_left_port").value) || 45682;
    const formRight = Number(get("eye_right_port").value) || 45683;
    const liveTarget = state.status?.running ? state.status?.active_target : null;
    if (liveTarget?.headset_host) {
      return {
        kind: "active",
        host: liveTarget.headset_host,
        mouthPort: liveTarget.headset_port || formMouth,
        leftPort: liveTarget.eye_left_port || formLeft,
        rightPort: liveTarget.eye_right_port || formRight,
      };
    }
    return {
      kind: manualHost ? "manual" : "auto",
      host: manualHost,
      mouthPort: formMouth,
      leftPort: formLeft,
      rightPort: formRight,
    };
  }
  function activeCameraPort(camera, target) {
    if (camera === "eye_left") return target.leftPort;
    if (camera === "eye_right") return target.rightPort;
    return target.mouthPort;
  }
  function applyConfig(config) {
    state.config = config;
    if (!state.dirty) {
      makeMorphControls();
      const legacySmoothing = Number(config.smoothing_ms ?? 20);
      const fallbackCutoff = legacySmoothing > 0 ? Number((1000 / (2 * Math.PI * legacySmoothing)).toFixed(2)) : 8;
      const defaults = {
        eye_left_port: 45682, eye_right_port: 45683,
        filter_min_cutoff: fallbackCutoff, filter_beta: 4, filter_d_cutoff: 1,
        inference_fps: 45, gpu_device_id: -1, cpu_threads: 0,
      };
      for (const key of [...TEXT_FIELDS, ...NUMBER_FIELDS]) {
        const value = config[key] ?? defaults[key];
        const strVal = value == null ? "" : String(value);
        const el = get(key);
        if (key === "cpu_threads" && strVal !== "" && ![...el.children].some(opt => opt.value === strVal)) {
          const opt = doc.createElement("option");
          opt.value = strVal;
          opt.textContent = strVal;
          el.append(opt);
        }
        el.value = strVal;
      }
      state.draftCamera = null;
      if (!state.busy && !state.status?.running) get("preview-camera").value = config.preview_camera ?? "mouth";
      syncInferenceFpsSlider();
      renderGpuAdapters();
      get("output_enabled").checked = config.output_enabled === true;
      get("filter_enabled").checked = config.filter_enabled !== undefined ? config.filter_enabled === true : legacySmoothing > 0;
      state.channelSources = resolveChannelSources(config.mouth_mode, config.hybrid_channels, config.channel_sources);
    }
  }
  function applyCympleRelay(relay) {
    if (!relay?.config || state.relayDirty) return;
    const cfg = relay.config;
    const target = activeTarget();
    get("cymple-host").value = cfg.cymple_host ?? "127.0.0.1";
    get("cymple-port").value = String(cfg.cymple_port ?? 23303);
    if (!state.relayLeftAuto) {
      get("cymple-left-port").value = String((relay.running || state.relayLeftManual) ? (relay.left_port ?? cfg.left_port ?? target.leftPort) : target.leftPort);
    }
    if (!state.relayRightAuto) {
      get("cymple-right-port").value = String((relay.running || state.relayRightManual) ? (relay.right_port ?? cfg.right_port ?? target.rightPort) : target.rightPort);
    }
    get("cymple-left-rotate").value = String(cfg.left_rotate ?? 0);
    get("cymple-right-rotate").value = String(cfg.right_rotate ?? 0);
    get("cymple-left-hflip").checked = cfg.left_hflip === true;
    get("cymple-left-vflip").checked = cfg.left_vflip === true;
    get("cymple-right-hflip").checked = cfg.right_hflip === true;
    get("cymple-right-vflip").checked = cfg.right_vflip === true;
  }
  function applyDiscoveredEyePorts(device) {
    if (!device?.streams) return;
    const left = device.streams.find(s => s.id === "eye_left")?.port;
    const right = device.streams.find(s => s.id === "eye_right")?.port;
    if (left) get("eye_left_port").value = String(left);
    if (right) get("eye_right_port").value = String(right);
    if (state.status?.cymple_relay?.running) return;
    if (left && !state.relayLeftManual) { get("cymple-left-port").value = String(left); state.relayLeftAuto = true; }
    if (right && !state.relayRightManual) { get("cymple-right-port").value = String(right); state.relayRightAuto = true; }
  }
  function readCympleRelayOptions() {
    const target = activeTarget();
    return {
      headset_host: target.host,
      cymple_host: get("cymple-host").value.trim(),
      cymple_port: Number(get("cymple-port").value),
      left_port: state.relayLeftManual ? Number(get("cymple-left-port").value) : target.leftPort,
      right_port: state.relayRightManual ? Number(get("cymple-right-port").value) : target.rightPort,
      left_rotate: Number(get("cymple-left-rotate").value),
      left_hflip: get("cymple-left-hflip").checked === true,
      left_vflip: get("cymple-left-vflip").checked === true,
      right_rotate: Number(get("cymple-right-rotate").value),
      right_hflip: get("cymple-right-hflip").checked === true,
      right_vflip: get("cymple-right-vflip").checked === true,
    };
  }
  function renderCympleRelay(current) {
    const sealed = Boolean(state.status?.capture_control?.sealed_c);
    const readOnly = Boolean(state.status?.read_only);
    get("cymple-relay").hidden = sealed || readOnly;
    const relay = state.status?.cymple_relay;
    const relayRunning = relay?.running === true;
    const capturePending = ["starting", "recording", "stopping"].includes(state.status?.capture_control?.state);
    const blocked = !current.current || Boolean(state.busy) || sealed || readOnly || capturePending || state.stoppedByUser;
    const relayState = current.current ? (relay?.state ?? "idle") : "offline";
    const statusKey = {idle: "cympleStateIdle", connecting: "cympleStateConnecting", running: "cympleStateRunning",
      reconnecting: "cympleStateReconnecting", offline: "offline"}[relayState] ?? "cympleStateIdle";
    get("cymple-relay-status").textContent = t(statusKey);
    get("cymple-relay-status").setAttribute("data-state", !current.current ? "offline" :
      relayState === "running" ? "running" : ["connecting", "reconnecting"].includes(relayState) ? "connecting" : "stopped");
    get("cymple-relay-start").hidden = relayRunning;
    get("cymple-relay-stop").hidden = !relayRunning;
    get("cymple-relay-start").disabled = blocked || relayRunning;
    get("cymple-relay-stop").disabled = blocked || !relayRunning;
    for (const id of RELAY_OPTION_IDS) get(id).disabled = blocked || relayRunning;
    get("cymple-relay-endpoint").textContent = current.current && relayRunning && relay?.source_host ?
      `${relay.source_host} (${relay.left_port}/${relay.right_port}) → ${relay.cymple_host}:${relay.cymple_port}` :
      `→ ${get("cymple-host").value.trim() || "127.0.0.1"}:${get("cymple-port").value || 23303}`;
    for (const [side, key] of [["left", "eye_left"], ["right", "eye_right"]]) {
      const eye = current.current ? relay?.eyes?.[key] : null;
      const eyeStateKey = {idle: "cympleStateIdle", connecting: "cympleStateConnecting",
        streaming: "cympleStateStreaming", reconnecting: "cympleStateReconnecting"}[eye?.state ?? "idle"] ?? "cympleStateIdle";
      get(`cymple-${side}-state`).textContent = t(eyeStateKey);
      get(`cymple-${side}-metrics`).textContent = !eye || (!relayRunning && !(eye.frames > 0)) ? "—" :
        `${fixed(eye.fps)} fps · ${fixed(eye.avg_kb)} KB/f · ${eye.frames} ${t("cympleRelayFrames")}`;
    }
    const eyeErrors = current.current ? ["eye_left", "eye_right"].map(k => relay?.eyes?.[k]?.error).filter(Boolean) : [];
    const rawErr = state.relayError || (current.current ? relay?.error : "") || eyeErrors.join(" · ");
    get("cymple-relay-error").hidden = !state.relayErrorKey && !rawErr;
    get("cymple-relay-error").textContent = state.relayErrorKey ? t(state.relayErrorKey) : rawErr ? errorMessage(state.language, rawErr) : "";
  }
  function renderPages() {
    for (const page of PAGES) {
      const active = state.page === page;
      get(`page-${page}`).hidden = !active;
      get(`page-${page}`).setAttribute("aria-hidden", String(!active));
      const link = get(`nav-${PAGE_NAV[page]}`);
      link.setAttribute("class", `nav-link${active ? " active" : ""}`);
      if (active) link.setAttribute("aria-current", "page"); else link.removeAttribute("aria-current");
    }
    const calibPageMode = state.page === "recording" && isCalibPreset();
    const loraPageMode = state.page === "recording" && isLoraPreset();
    get("title").textContent = t(calibPageMode ? "calibPageTitle" : `${state.page}Title`);
    get("page-intro").textContent = t(calibPageMode ? "calibPageIntro" : `${state.page}Intro`);
    get("recording-title").textContent = t(calibPageMode ? "calibPageTitle" : "recordingTitle");
    get("record-help").textContent = t(calibPageMode ? "calibPageHelp" : loraPageMode ? "loraRecordHelp" : "recordHelp");
    get("connection-setup").hidden = !["tracking", "recording"].includes(state.page);
    get("connection-setup").setAttribute("class", `setup-grid${state.page === "recording" ? " capture-setup" : ""}`);
    get("model-setup").hidden = state.page !== "tracking";
    get("first-model-help").hidden = Boolean(get("model_path").value.trim());
    if (["tracking", "recording"].includes(state.page) && state.cameraPage !== state.page) {
      get(`camera-slot-${state.page}`).append(get("camera-panel")); state.cameraPage = state.page;
    }
  }
  function navigate(page, updateHash = true) {
    if (!PAGES.includes(page) || state.destroyed) return;
    const trainingPageAvailable = state.status?.personal_lora?.available === true || state.status?.training?.available !== false;
    if (page === "training" && !trainingPageAvailable) page = "tracking";
    const prevPage = state.page;
    state.page = page;
    if (prevPage === "recording" && page !== "recording") {
      if (state.calib.active && !state.calib.paused) {
        void pauseCalibration();
      }
      const hadReviewBlobs = state.reviewThumbUrls.size > 0 || Boolean(state.reviewFocusUrl);
      revokeReviewUrls();
      if (tauriCore || hadReviewBlobs) {
        state.reviews = null;
        state.reviewFocus = null;
        state.reviewSelected.clear();
        get("review-grid").replaceChildren();
        get("review-image").hidden = true;
        get("review-image").removeAttribute("src");
      }
    }
    render();
    if (page === "training" && state.status?.personal_lora?.available === true && !state.status?.personal_lora?.running && !state.busy && !state.lora.busyAction) {
      void refreshPersonalLora();
    }
    if (updateHash && navigation && navigation.location.hash !== `#/${page}`) navigation.location.hash = `#/${page}`;
    if (updateHash) { navigation?.scrollTo?.({top: 0, behavior: "auto"}); get("title").focus?.({preventScroll: true}); }
  }
  const hashChanged = () => navigate(routePage(navigation.location.hash), false);
  function renderConnection(current) {
    const host = get("headset_host").value.trim(), port = Number(get("headset_port").value), selected = host ? `${host}:${port}` : "";
    const key = JSON.stringify([state.discovered, selected, state.language]);
    if (key !== state.discoveryKey) {
      state.discoveryKey = key; const selector = get("headset-select"); selector.replaceChildren();
      const add = (value, title) => { const option = doc.createElement("option"); option.value = value; option.textContent = title; selector.append(option); };
      add("", t(state.discovered.length ? "chooseHeadset" : "noHeadset"));
      for (const device of state.discovered) add(`${device.host}:${device.port}`, `${device.name} · ${device.host}`);
      if (host && !state.discovered.some(item => item.host === host && item.port === port)) add(selected, `${t("manualHeadset")} · ${host}`);
      selector.value = selected;
    }
    const verified = state.discovered.some(item => item.host === host && item.port === port);
    get("discover").textContent = t(state.discovering ? "discovering" : "discover");
    get("discover").disabled = state.discovering || !current.current || Boolean(state.busy) || current.running || state.stoppedByUser;
    get("headset-select").disabled = state.discovering || Boolean(state.busy) || current.running || !current.current || state.stoppedByUser;
    get("discovery-badge").textContent = t(verified ? "headsetFound" : host ? "manualHeadset" : "autoDiscovery");
    get("discovery-info").textContent = state.discoveryError ? errorMessage(state.language, state.discoveryError) :
      t(state.discovering ? "discoverySearching" : state.discovered.length ? "discoveryFound" : state.discoveryDone ? "discoveryEmpty" : "discoveryHelp");
    const path = get("model_path").value.trim();
    const foncEnabled = state.status?.model?.fonc_enabled === true;
    const personalInfo = state.status?.model?.personal_head ?? null;
    const personalActive = state.status?.model?.personal_head_active === true || personalInfo?.active === true;
    const calibratedCount = Array.isArray(personalInfo?.calibrated_channels) ? personalInfo.calibrated_channels.length : 0;
    const calibBusy = state.calib.active || state.calib.starting;
    const defaultId = state.status?.default_model_id;
    const loadedId = state.status?.model?.model_id;
    const modelFileExists = state.status?.model_file_exists !== false;
    const isPersonalModel = state.status?.personal_lora?.active_is_personal === true;
    const loraBaseCompat = state.status?.personal_lora?.base_model?.compatible;
    const loraBaseReady = loraBaseCompat === true;
    const filenameLooksDefault = /(?:^|[\\/])(?:mouth50-lite-v2[\\/])?pico_mouth50_lite_v2\.onnx$/i.test(path) && loraBaseCompat !== false;
    const isDefaultReady = Boolean(path) && modelFileExists && (
      (isPersonalModel && loraBaseReady) ||
      path === state.defaultModelPath ||
      (Boolean(defaultId) && loadedId === defaultId) ||
      filenameLooksDefault
    );
    const isLegacyModel = Boolean(path) && !isDefaultReady && (
      /(?:^|[\\/])(?:v24a-fp16[\\/])?vft_student_50(?:_fp16)?\.onnx$/i.test(path) ||
      loadedId === "76a786a8-b6de-4f18-aaa4-073dd1549277"
    );
    const fileName = path ? path.split(/[\\/]/).pop() : "";
    get("model-name").textContent = !path ? t("noModel")
      : isPersonalModel ? `${fileName} · ${t("loraTagPersonal")}`
      : isDefaultReady ? `${fileName} · ${t("modelTagLight")}`
      : isLegacyModel ? `${fileName} · ${t("modelTagLegacy")}`
      : fileName;
    get("model-upgrade-notice").hidden = !isLegacyModel;
    get("model-upgrade-notice").textContent = isLegacyModel ? t("modelUpgradeNotice") : "";
    const dlProg = state.status?.default_model_download;
    let dlBtnText = t(isLegacyModel ? "upgradeToC2a" : "downloadV24a");
    if (state.downloadingDefault) {
      if (dlProg?.active && dlProg.total_bytes > 0) {
        const mbDone = (dlProg.downloaded_bytes / 1048576).toFixed(1);
        const mbTotal = (dlProg.total_bytes / 1048576).toFixed(1);
        const pct = Math.min(100, Math.round((dlProg.downloaded_bytes * 100) / dlProg.total_bytes));
        const src = dlProg.source ? ` · ${dlProg.source}` : "";
        dlBtnText = `${t("downloadingV24a")} ${mbDone}/${mbTotal} MB (${pct}%)${src}`;
      } else {
        dlBtnText = t("downloadingV24a");
      }
    }
    get("default-download").textContent = dlBtnText;
    get("default-download").hidden = isDefaultReady;
    get("model-mirror-box").hidden = isDefaultReady;
    get("default-mirror").placeholder = t("modelMirror");
    get("head-guide").textContent = t("headGuide");
    get("head-guide").hidden = !path;
    get("lora-guide").hidden = !(state.status?.personal_lora?.available === true) || Boolean(state.status?.capture_control?.sealed_c) || Boolean(state.status?.read_only);
    get("lora-guide").disabled = state.downloadingDefault || state.stoppedByUser;
    get("head-reset").textContent = t("headReset");
    get("head-status-badge").hidden = !foncEnabled && !isPersonalModel;
    get("head-status-badge").textContent = isPersonalModel
      ? (personalActive ? t("loraTagPersonalCalib") : t("loraTagPersonal"))
      : personalActive
      ? (calibratedCount > 0 ? `${t("headBadgeActive")} (${calibratedCount}/24)` : t("headBadgeActive"))
      : t("headBadgeDefault");
    get("head-status-badge").setAttribute("data-active", String(personalActive || isPersonalModel));
    const captureBusy = ["starting", "recording", "stopping"].includes(state.status?.capture_control?.state) || ["recording", "collecting"].includes(state.status?.recording?.state);
    const loraBusyOrRunning = state.status?.personal_lora?.running === true || Boolean(state.lora.busyAction);
    get("default-download").disabled = state.downloadingDefault || state.pickingModel || calibBusy || loraBusyOrRunning || Boolean(state.busy) || captureBusy || Boolean(state.status?.capture_control?.sealed_c) || Boolean(state.status?.read_only) || state.stoppedByUser;
    get("head-guide").disabled = state.downloadingDefault || loraBusyOrRunning || Boolean(state.status?.read_only) || Boolean(state.status?.capture_control?.sealed_c) || state.stoppedByUser;
    get("head-reset").hidden = !foncEnabled || (!personalActive && state.headMessageKey !== "headRestored");
    get("head-reset").disabled = state.downloadingDefault || loraBusyOrRunning || !foncEnabled || calibBusy || Boolean(state.busy) || state.stoppedByUser;
    const recoveryWarn = state.status?.model?.personal_head?.recovery_warning;
    const headMsg = state.headMessageKey ? t(state.headMessageKey) : recoveryWarn ? t("headRecovered") : "";
    get("head-progress").hidden = !headMsg;
    get("head-progress").textContent = headMsg;
    get("model-location").textContent = path || t("modelOptional");
    get("model-location").setAttribute("title", path);
    get("model-browse").textContent = t(state.pickingModel ? "choosingModel" : "browseModel");
    get("model-browse").disabled = state.pickingModel || loraBusyOrRunning || !current.current || Boolean(state.busy) || current.running || state.stoppedByUser;
  }
  async function discover() {
    if (state.discovering || state.destroyed || view().running || state.status?.read_only) return;
    state.discovering = true; state.discoveryError = ""; render();
    try {
      const result = await requestJson(fetcher, "/api/discovery", undefined, 10000);
      if (state.destroyed) return;
      state.discovered = result.devices; state.discoveryDone = true;
      if (result.devices.length === 1 && !state.dirty && !view().running) {
        const device = result.devices[0];
        const streams = device.streams ?? [];
        const discMouth = streams.find(s => s.id === "mouth")?.port ?? device.port;
        const discLeft = streams.find(s => s.id === "eye_left")?.port;
        const discRight = streams.find(s => s.id === "eye_right")?.port;
        const changed = get("headset_host").value !== device.host
          || Number(get("headset_port").value) !== discMouth
          || (discLeft && Number(get("eye_left_port").value) !== discLeft)
          || (discRight && Number(get("eye_right_port").value) !== discRight);
        applyDiscoveredEyePorts(device);
        if (changed) {
          get("headset_host").value = device.host;
          get("headset_port").value = String(discMouth);
          state.dirty = true;
        }
      }
    } catch (error) { if (!state.destroyed) { state.discovered = []; state.discoveryError = error.message; } }
    finally { state.discovering = false; if (!state.destroyed) render(); }
  }
  function useDefaultModel(path) {
    state.defaultModelPath = path;
    get("model_path").value = path;
    state.dirty = true;
  }
  async function chooseModel() {
    if (get("model-browse").disabled || state.destroyed || state.downloadingDefault || state.lora.busyAction) return;
    state.pickingModel = true; state.error = ""; render();
    try {
      const result = await requestJson(fetcher, "/api/model/select", {initial: get("model_path").value.trim()}, 300000);
      if (!state.destroyed && !result.cancelled) {
        const shouldAutoCommitBase = state.lora.selectingBaseFromTrain || (state.status?.personal_lora?.available === true && state.status?.personal_lora?.base_model?.compatible === false);
        if (shouldAutoCommitBase) {
          state.lora.selectingBaseFromTrain = false;
          state.generation++;
          const saved = await requestJson(fetcher, "/api/config", {model_path: result.path}, 20000);
          if (!state.destroyed) {
            if (result.default_model) state.defaultModelPath = result.path;
            get("model_path").value = result.path;
            if (saved) state.config = saved;
            await pollStatus();
          }
        } else if (result.default_model) {
          useDefaultModel(result.path);
        } else {
          get("model_path").value = result.path;
          state.dirty = true;
        }
      }
    } catch (error) { if (!state.destroyed) state.error = error.message; }
    finally { state.pickingModel = false; if (!state.destroyed) render(); }
  }
  async function pollStatus() {
    if (state.polling || state.busy || state.lora.busyAction || state.destroyed) return; state.polling = true; const generation = state.generation; const catSeq = ++state.lora.catalogReqSeq; const wasOnline = state.online; const wasConnected = Boolean(state.status?.running && state.status?.connected);
    try {
      const status = await requestJson(fetcher, "/api/status", undefined, 3500);
      if (generation !== state.generation || state.destroyed) return;
      const cfg = status.config ?? await requestJson(fetcher, "/api/config");
      if (generation !== state.generation || state.destroyed) return;
      if (catSeq < state.lora.catalogAppliedSeq && state.status?.personal_lora) {
        status.personal_lora = state.status.personal_lora;
      } else {
        state.lora.catalogAppliedSeq = catSeq;
      }
      state.status = status; applyConfig(cfg); applyCympleRelay(status.cymple_relay); state.online = true; state.at = now(); state.guideAt = state.at; state.pollError = "";
      const isConnected = Boolean(status.running && status.connected && !status.last_error);
      if (!wasOnline || (!wasConnected && isConnected)) state.error = "";
      if (state.calib.active && !status.running) {
        clearCalibTimer();
        state.calib.active = false;
        state.calib.paused = false;
        state.calib.phase = "idle";
        state.calib.error = "";
        state.calib.errorKey = "calibStopped";
      }
      const record=status.recording;
      const saved=status.managed_capture && record?.state==="stopped" && record.session_id &&
        ["completed","error"].includes(status.capture_control?.state);
      if (saved && state.archiveKey!==record.session_id) {
        state.archiveKey=record.session_id;
        void loadPresets();
      }
    } catch (error) { if (generation === state.generation && !state.destroyed) { state.online = false; state.pollError = error.message; } }
    finally { state.polling = false; if (!state.destroyed) render(); }
  }
  function readForm() {
    makeMorphControls();
    const config = Object.fromEntries(TEXT_FIELDS.map(key => [key, get(key).value.trim()]));
    for (const key of NUMBER_FIELDS) config[key] = Number(get(key).value);
    const channelSources = resolveChannelSources("curated", null, state.channelSources);
    const mouth_mode = matchingPreset(channelSources);
    const channel_sources = mouth_mode === "custom" ? channelSources : null;
    const filter_enabled = get("filter_enabled").checked;
    const smoothing_ms = !filter_enabled ? 0 : (config.filter_min_cutoff > 0 ? Number((1000 / (2 * Math.PI * config.filter_min_cutoff)).toFixed(2)) : 0);
    const preview_camera = state.draftCamera ?? state.config?.preview_camera ?? "mouth";
    return {...config, preview_camera, filter_enabled, smoothing_ms, mouth_mode, hybrid_channels: null, channel_sources, output_enabled: get("output_enabled").checked, output_host: "127.0.0.1", model_kind: "face50"};
  }
  async function control(key, action, {reportError = true} = {}) {
    if (state.busy || state.lora.busyAction || state.downloadingDefault || state.pickingModel || state.destroyed || state.status?.read_only) return; state.busy = key; state.generation++;
    if (reportError) { state.error = ""; state.errorKey = ""; }
    render();
    try { await action(); state.status = await requestJson(fetcher, "/api/status"); applyConfig(state.status.config ?? state.config); applyCympleRelay(state.status.cymple_relay); state.online = true; state.at = now(); state.guideAt = state.at; state.pollError = ""; }
    catch (error) {
      if (reportError) state.error = error.message;
      try {
        const status = await requestJson(fetcher, "/api/status", undefined, 3500);
        if (!state.destroyed) { state.status = status; applyConfig(status.config ?? state.config); applyCympleRelay(status.cymple_relay); state.online = true; state.at = now(); state.guideAt = state.at; state.pollError = ""; }
      } catch {}
    }
    finally { state.busy = ""; if (!state.destroyed) render(); }
  }
  async function persistConfig() { const saved = await requestJson(fetcher, "/api/config", readForm(), 20000); state.dirty = false; state.draftCamera = null; applyConfig(saved); }
  function validate(mode, modelRequired = true) {
    const fps = Number(get("inference_fps").value);
    const validFps = Number.isInteger(fps) && (fps === 0 || (fps >= 15 && fps <= 90));
    if (modelRequired && !get("model_path").value.trim() || mode === "live" && !get("headset_host").value.trim()) state.errorKey = "required";
    else if (!get("settings").checkValidity() || !validFps) {
      state.errorKey = "invalidSettings";
      const invalidEl = !validFps ? get("inference_fps") : [...TEXT_FIELDS, ...NUMBER_FIELDS].map(get).find(el => el?.validity && !el.validity.valid);
      if (invalidEl) {
        let parent = invalidEl.parentElement;
        let inPreferences = false;
        while (parent) {
          if (parent.id === "page-preferences") inPreferences = true;
          if (parent.tagName?.toUpperCase() === "DETAILS") parent.open = true;
          parent = parent.parentElement;
        }
        if (inPreferences && state.page !== "preferences") {
          navigate("preferences");
        }
        render();
        invalidEl.focus?.();
        return false;
      }
    }
    else return true; render(); return false;
  }
  async function save() { if (!get("save").disabled && validate("save", false)) await control("saving", persistConfig); }
  async function start(mode = "live", camera = null, buttonId = null) {
    const btnId = buttonId ?? (mode === "capture" ? (camera ? "preview-open" : "capture") : "start");
    if (get(btnId).disabled || !validate(mode === "capture" ? "live" : mode, mode !== "capture")) return;
    state.previewError = false;
    const payload = camera ? {mode, camera} : {mode};
    await control("starting", async () => { await persistConfig(); await requestJson(fetcher, "/api/start", payload, 60000); });
  }
  async function switchCamera() {
    if (state.busy || state.destroyed) return;
    state.previewError = false;
    const camera = get("preview-camera").value || "mouth";
    if (!view().running) {
      state.draftCamera = camera;
      if (camera !== (state.config?.preview_camera ?? "mouth")) state.dirty = true;
      state.errorKey = "";
      render();
      return;
    }
    if (state.status?.capture_only !== true) return;
    const target = activeTarget();
    const liveTarget = state.status?.active_target;
    if (!target.host || !liveTarget?.session_id || !liveTarget?.service_generation) {
      render();
      return;
    }
    const payload = {
      mode: "capture",
      camera,
      headset_host: target.host,
      headset_port: target.mouthPort,
      eye_left_port: target.leftPort,
      eye_right_port: target.rightPort,
      expected_session_id: String(liveTarget.session_id),
      expected_service_generation: String(liveTarget.service_generation),
    };
    await control("starting", async () => {
      await requestJson(fetcher, "/api/stop", {}, 20000);
      await requestJson(fetcher, "/api/start", payload, 60000);
    });
  }
  async function stop() {
    if (!get("stop").disabled) {
      if (state.calib.active || state.calib.starting) await cancelCalibration();
      state.previewError = false;
      await control("stopping", () => requestJson(fetcher, "/api/stop", {}, 20000));
    }
  }
  async function cympleRelay(action) {
    if (state.status?.read_only || state.status?.capture_control?.sealed_c) return;
    const btn = get(action === "start" ? "cymple-relay-start" : "cymple-relay-stop");
    if (btn.disabled) return;
    state.relayError = ""; state.relayErrorKey = "";
    const options = action === "start" ? readCympleRelayOptions() : null;
    const validPort = p => Number.isInteger(p) && p >= 1 && p <= 65535;
    if (action === "start" && !(options.cymple_host && validPort(options.cymple_port) && validPort(options.left_port) && validPort(options.right_port) && [0, 90, 180, 270].includes(options.left_rotate) && [0, 90, 180, 270].includes(options.right_rotate))) {
      state.relayErrorKey = "cympleInvalidConfig";
      render();
      return;
    }
    await control(action === "start" ? "starting" : "stopping", async () => {
      try {
        await requestJson(fetcher, "/api/cymple-relay", {action, ...(options ?? {})}, 15000);
        state.relayDirty = false;
        state.relayLeftAuto = false;
        state.relayRightAuto = false;
      } catch (error) {
        state.relayError = error.message;
        throw error;
      }
    }, {reportError: false});
  }
  async function record(action, stepIndex) {
    const button = {begin: "record-start", stop: "record-stop", cancel: "record-cancel", ready: "guide-ready", finish: "guide-finish", confirm: "guide-confirm", skip: "guide-skip", pause:"guide-pause",resume:"guide-pause",select_step:"guide-select"}[action]; if (!button || get(button).disabled) return;
    if (action === "begin" && !validate(state.status?.managed_capture ? "capture" : "live", false)) return;
    await control("working", async () => {
      if (action === "begin" && state.status?.managed_capture && state.dirty) await persistConfig();
      const forceGuided = get("guide-enabled").checked || isLoraPreset();
      await requestJson(fetcher, "/api/recording", {action, ...(action === "begin" ? {person_id: get("person_id").value.trim(), confirmed: get("record-consent").checked, guide: forceGuided, stage: get("label-stage").value,
        receive_results: get("receive-results").checked,
        ...(forceGuided ? {preset_id:state.selectedPreset,automatic:get("guide-mode").value!=="manual",
          prepare_seconds:get("guide-mode").value==="manual"?7:Number(get("guide-prepare").value || 7), step_index:state.startStep,
          ...(state.selectedPreset==="continuation" && state.continuation?.session_id ? {continuation_session_id:state.continuation.session_id} : {})} : {})} :
        {guide_frame:state.status?.recording?.guide?.frame,step_index:stepIndex})}, 20000);
      if(action==="begin")state.presetPreview=false;
      get("record-consent").checked = false;
    });
  }
  async function train(action = "begin") {
    if (get(action === "cancel" ? "train-cancel" : "train-start").disabled) return;
    const args = Object.fromEntries([...trainInputs].map(([name, {input}]) => [name, input.type === "number" ? Number(input.value) : input.value.trim()]));
    await control("working", () => requestJson(fetcher, "/api/training", {action, operation: get("train-action").value, args}, 20000));
  }
  async function refreshPersonalLora({manual = false, allowDuringBusy = false} = {}) {
    if (state.destroyed || state.stoppedByUser || state.status?.personal_lora?.available !== true) return;
    if (!allowDuringBusy && state.lora.busyAction) return;
    const mySeq = ++state.lora.refreshSeq;
    const catSeq = ++state.lora.catalogReqSeq;
    const generation = state.generation;
    state.lora.refreshPending = true;
    if (manual) state.lora.error = "";
    const targetPresetId = LORA_MODE_TO_PRESET[state.lora.mode] ?? "lora_curated";
    if (!availablePresets().some(p => p.id === targetPresetId)) void loadPresets();
    render();
    try {
      const res = await requestJson(fetcher, "/api/personal-lora", {action: "refresh"}, 10000);
      if (generation === state.generation && mySeq === state.lora.refreshSeq && catSeq >= state.lora.catalogAppliedSeq && (allowDuringBusy || !state.lora.busyAction) && !state.destroyed && state.status) {
        state.lora.catalogAppliedSeq = catSeq;
        state.status.personal_lora = res;
      }
    } catch (error) {
      if (manual && generation === state.generation && !state.destroyed) state.lora.error = error.message;
    } finally {
      if (mySeq === state.lora.refreshSeq) state.lora.refreshPending = false;
      if (!state.destroyed) render();
    }
  }
  async function startPersonalLora() {
    if (get("lora-start").disabled || state.destroyed || state.busy || state.lora.busyAction || state.downloadingDefault || state.pickingModel) return;
    if (state.status?.read_only || state.status?.capture_control?.sealed_c) return;
    if (state.calib.active || state.calib.starting) return;
    const captureBusy = ["starting", "recording", "stopping"].includes(state.status?.capture_control?.state) || ["recording", "collecting"].includes(state.status?.recording?.state);
    if (captureBusy) return;
    const targetSessionPath = state.lora.sessionPath;
    const targetMode = state.lora.mode;
    const targetBackend = state.lora.backend;
    if (!targetSessionPath) return;
    state.lora.error = "";
    state.lora.stoppedLiveNotice = false;
    state.lora.switchMsgKey = "";
    state.lora.switchTargetPath = "";
    state.lora.busyAction = "start";
    state.lora.refreshSeq++;
    state.generation++;
    render();
    let stoppedLive = false;
    try {
      if (view().running) {
        await requestJson(fetcher, "/api/stop", {}, 20000);
        stoppedLive = true;
        if (state.destroyed) return;
        try {
          const stoppedStatus = await requestJson(fetcher, "/api/status", undefined, 3500);
          if (!state.destroyed) {
            state.status = stoppedStatus;
            state.online = true; state.at = now(); state.guideAt = state.at; state.pollError = "";
          }
        } catch {}
      }
      const res = await requestJson(fetcher, "/api/personal-lora", {
        action: "start",
        session_path: targetSessionPath,
        mode: targetMode,
        backend: targetBackend,
      }, 20000);
      if (!state.destroyed && state.status) state.status.personal_lora = res;
    } catch (error) {
      if (!state.destroyed) {
        // Resync once in case request timed out after backend actually started.
        try {
          const synced = await requestJson(fetcher, "/api/status", undefined, 3500);
          if (!state.destroyed) {
            state.status = synced;
            if (synced?.personal_lora?.running === true) {
              state.lora.error = "";
              state.lora.stoppedLiveNotice = false;
            } else {
              state.lora.error = error.message;
              state.lora.stoppedLiveNotice = stoppedLive;
            }
          }
        } catch {
          state.lora.error = error.message;
          state.lora.stoppedLiveNotice = stoppedLive;
        }
      }
    } finally {
      state.lora.busyAction = "";
      if (!state.destroyed) render();
    }
  }
  async function cancelPersonalLora() {
    if (get("lora-cancel").disabled || state.destroyed || state.lora.busyAction || state.status?.read_only || state.status?.capture_control?.sealed_c) return;
    state.lora.error = "";
    state.lora.busyAction = "cancel";
    state.lora.refreshSeq++;
    state.generation++;
    render();
    try {
      const res = await requestJson(fetcher, "/api/personal-lora", {action: "cancel"}, 20000);
      if (!state.destroyed && state.status) state.status.personal_lora = res;
    } catch (error) {
      if (!state.destroyed) state.lora.error = error.message;
    } finally {
      state.lora.busyAction = "";
      if (!state.destroyed) render();
    }
  }
  async function applyPersonalModel(modelPath, messageKey = "loraAppliedMsg") {
    if (!modelPath || state.destroyed || state.busy || state.lora.busyAction || state.downloadingDefault || state.pickingModel || state.status?.personal_lora?.running || state.status?.read_only || state.status?.capture_control?.sealed_c) return;
    const wasRunning = view().running;
    state.lora.error = "";
    state.lora.busyAction = "apply";
    state.lora.refreshSeq++;
    state.generation++;
    render();
    try {
      // Only update model_path — never touch routing preset, filter parameters, or stale_ms.
      const saved = await requestJson(fetcher, "/api/config", {model_path: modelPath}, 20000);
      if (state.destroyed) return;
      get("model_path").value = modelPath;
      if (saved) state.config = saved;
      state.lora.switchMsgKey = (messageKey === "loraAppliedMsg" && wasRunning) ? "loraAppliedStoppedMsg" : messageKey;
      state.lora.switchTargetPath = modelPath;
      try {
        const status = await requestJson(fetcher, "/api/status", undefined, 3500);
        if (!state.destroyed) {
          state.status = status;
          applyConfig(status.config ?? state.config);
          applyCympleRelay(status.cymple_relay);
          state.online = true; state.at = now(); state.guideAt = state.at; state.pollError = "";
        }
      } catch {}
      await refreshPersonalLora({allowDuringBusy: true});
    } catch (error) {
      if (!state.destroyed) state.lora.error = error.message;
    } finally {
      state.lora.busyAction = "";
      if (!state.destroyed) render();
    }
  }
  async function deletePersonalModel(modelPath) {
    if (!modelPath || state.destroyed || state.busy || state.lora.busyAction) return;
    if (typeof globalThis.confirm === "function" && !globalThis.confirm(t("loraDeleteConfirm"))) return;
    state.lora.error = "";
    state.lora.busyAction = "delete";
    state.generation++;
    render();
    try {
      const res = await requestJson(fetcher, "/api/personal-lora", {action: "delete", model_path: modelPath}, 15000);
      if (!state.destroyed && state.status) state.status.personal_lora = res;
    } catch (error) {
      if (!state.destroyed) state.lora.error = error.message;
    } finally {
      state.lora.busyAction = "";
      if (!state.destroyed) render();
    }
  }
  function openLoraCapture() {
    if (state.status?.read_only || state.status?.capture_control?.sealed_c || state.calib.active || state.calib.starting) return;
    const presetId = LORA_MODE_TO_PRESET[state.lora.mode] ?? "lora_curated";
    if (!availablePresets().some(p => p.id === presetId)) {
      state.lora.error = t("loraErrPresetsLoading");
      void loadPresets();
      render();
      return;
    }
    previewPreset(presetId);
    navigate("recording");
  }
  async function checkUpdates(manual = false) {
    if (state.checkingUpdate || state.destroyed) return;
    state.checkingUpdate = true;
    state.updateManual = manual;
    if (manual) state.updateDismissed = false;
    render();
    try {
      const info = await requestJson(fetcher, manual ? "/api/update-check?force=1" : "/api/update-check", undefined, 12000);
      if (!state.destroyed) state.updateInfo = info;
    } catch (error) {
      if (!state.destroyed && manual) {
        state.updateInfo = {update_available: false, error: error.message};
      }
    } finally {
      state.checkingUpdate = false;
      if (!state.destroyed) render();
    }
  }
  async function quitService() {
    if (get("quit-service").disabled || state.destroyed || state.status?.read_only || state.lora.busyAction) return;
    if (state.status?.personal_lora?.running === true && typeof globalThis.confirm === "function" && !globalThis.confirm(t("loraQuitConfirm"))) return;
    state.busy = "quittingService";
    state.generation++;
    state.error = "";
    state.errorKey = "";
    render();
    try {
      await requestJson(fetcher, "/api/shutdown", {}, 5000);
      state.busy = "";
      state.online = false;
      state.stoppedByUser = true;
      destroy();
      render();
    } catch (error) {
      state.busy = "";
      state.error = error.message;
      if (!state.destroyed) render();
    }
  }
  async function refreshPreview() {
    if (state.destroyed || state.busy || state.previewBusy || doc.hidden || !["tracking", "recording"].includes(state.page) || !get("preview-enabled").checked || !view().video) return;
    state.previewBusy = true; const generation = state.previewGeneration, controller = new AbortController(); state.previewAbort = controller;
    const timeout = timers.setTimeout(() => controller.abort(), 2500);
    try {
      const response = await fetcher(`/api/preview.jpg?t=${now()}`, {cache: "no-store", signal: controller.signal});
      if (generation !== state.previewGeneration || state.destroyed || !view().video) return;
      if (response.status === 204) { clearPreview(); return; } if (!response.ok) throw Error(`HTTP ${response.status}`);
      const blob = await response.blob(); if (generation !== state.previewGeneration || state.destroyed || !view().video) return;
      if (state.previewUrl) urls.revokeObjectURL(state.previewUrl); state.previewUrl = urls.createObjectURL(blob); state.previewError = false;
      get("preview").src = state.previewUrl; get("preview").hidden = false; get("placeholder").hidden = true; get("empty-camera").hidden = true;
    } catch { if (generation === state.previewGeneration && !state.destroyed) { state.previewError = true; clearPreview(); render(); } }
    finally {
      timers.clearTimeout(timeout);
      if (state.previewAbort === controller) {
        state.previewBusy = false;
        state.previewAbort = null;
      }
    }
  }
  function isExpressionMonitorLive() {
    return !state.destroyed && !state.busy && !doc.hidden &&
      state.page === "diagnostics" && state.diagView !== "connection" &&
      !state.exprFrozen && state.status?.running === true && !state.exprEndpointMissing;
  }
  async function pollExpressions() {
    if (state.exprPromise) return state.exprPromise;
    if (!isExpressionMonitorLive()) return;
    const generation = state.generation;
    const controller = new AbortController();
    const timeout = timers.setTimeout(() => controller.abort(), 2000);
    state.exprPromise = (async () => {
      try {
        const response = await fetcher("/api/expressions", {method: "GET", cache: "no-store", signal: controller.signal});
        if (generation !== state.generation || state.destroyed) return;
        if (response.status === 404) { state.exprEndpointMissing = true; return; }
        if (!response.ok) return;
        const snap = await response.json();
        if (generation !== state.generation || state.destroyed || !state.status) return;
        const prevRunning = state.status.running;
        state.status = {
          ...state.status,
          running: snap.running,
          connected: snap.connected,
          source_mode: snap.source_mode,
          capture_only: snap.capture_only,
          prediction: snap.prediction,
          live_stock: snap.live_stock ?? state.status.live_stock,
          metrics: {...(state.status.metrics ?? {}), ...(snap.metrics ?? {})},
        };
        state.online = true;
        state.at = now();
        state.pollError = "";
        if (prevRunning !== snap.running) render();
        else renderExpressionPanel(view());
      } catch {}
      finally { timers.clearTimeout(timeout); state.exprPromise = null; }
    })();
    return state.exprPromise;
  }
  function scheduleExpressions(delayMs) {
    if (state.destroyed || doc.hidden) return;
    timers.clearTimeout(state.exprTimer);
    state.exprTimer = timers.setTimeout(expressionLoop, delayMs);
  }
  async function expressionLoop() {
    state.exprTimer = null;
    if (state.destroyed || doc.hidden || !isExpressionMonitorLive()) return;
    await pollExpressions();
    if (!state.destroyed && !doc.hidden && isExpressionMonitorLive()) {
      scheduleExpressions(EXPRESSION_POLL_MS);
    }
  }
  function schedulePreview() {
    if (state.destroyed || doc.hidden || state.previewTimer != null) return;
    const delay = 1000 / Math.min(30, Math.max(1, state.config?.preview_fps ?? 10));
    state.previewTimer = timers.setTimeout(previewLoop, delay);
  }
  function previewLoop() {
    state.previewTimer = null;
    if (state.destroyed || doc.hidden) return;
    void refreshPreview();
    schedulePreview();
  }
  function startPreviewLoop() {
    if (state.destroyed || doc.hidden || state.previewTimer != null) return;
    previewLoop();
  }
  function startStatusInterval() {
    if (state.destroyed || doc.hidden || state.interval != null) return;
    state.interval = timers.setInterval(() => {
      if (doc.hidden || state.destroyed) return;
      render();
      void pollStatus();
    }, 500);
  }
  function pauseBackgroundLoops() {
    if (state.interval != null) {
      timers.clearInterval(state.interval);
      state.interval = null;
    }
    if (state.previewTimer != null) {
      timers.clearTimeout(state.previewTimer);
      state.previewTimer = null;
    }
    if (state.exprTimer != null) {
      timers.clearTimeout(state.exprTimer);
      state.exprTimer = null;
    }
    state.previewGeneration++;
    state.previewAbort?.abort();
  }
  const onVisibilityChange = () => {
    if (state.destroyed) return;
    if (doc.hidden) {
      if (state.calib.active && !state.calib.paused) {
        void pauseCalibration("", "calibHiddenPaused");
      }
      pauseBackgroundLoops();
      void reportVisual().catch(() => {});
      return;
    }
    if (state.online) state.at = now();
    return pollStatus().finally(() => {
      if (!state.destroyed && !doc.hidden) {
        startStatusInterval();
        startPreviewLoop();
        if (isExpressionMonitorLive()) scheduleExpressions(EXPRESSION_POLL_MS);
      }
    });
  };
  doc.addEventListener?.("visibilitychange", onVisibilityChange);
  function setLanguage(language) { if (!Object.hasOwn(messages, language)) return; state.language = language; try { storage?.setItem(LANGUAGE_KEY, language); } catch {} syncTrayLanguage(language); render(); }
  get("settings").addEventListener("submit", event => { event.preventDefault(); return start(); });
  for (const event of ["input", "change"]) {
    const changed = () => { state.dirty = true; state.errorKey = ""; render(); };
    get("settings").addEventListener(event, e => { if (!e?.target || [...TEXT_FIELDS, ...NUMBER_FIELDS, ...CHECK_FIELDS].includes(e.target.id)) changed(); });
    get("page-preferences").addEventListener(event, e => { if (!e?.target || [...TEXT_FIELDS, ...NUMBER_FIELDS, ...CHECK_FIELDS].includes(e.target.id)) changed(); });
    get("inference_fps_slider").addEventListener(event, () => {
      get("inference_fps").value = get("inference_fps_slider").value;
      changed();
    });
  }
  for (const [id, mode] of [["preset-curated", "curated"], ["preset-hybrid", "hybrid"], ["preset-model-only", "model_only"]]) {
    get(id).addEventListener("click", () => {
      state.channelSources = {...MOUTH_PRESETS[mode]};
      state.dirty = true; state.errorKey = ""; render();
    });
  }
  for (const [id, filterKey] of [["filter-all", "all"], ["filter-stock", "stock"], ["filter-model", "model"], ["filter-limited", "limited"]]) {
    get(id).addEventListener("click", () => { state.channelFilter = filterKey; render(); });
  }
  get("channel-search").addEventListener("input", () => { state.channelQuery = get("channel-search").value; render(); });
  get("discover").addEventListener("click", discover);
  const dinov3License=get("dinov3-license");
  wireExternalLink(dinov3License,dinov3License.getAttribute?.("href"));
  function clearCalibTimer() {
    if (state.calib.timer != null) {
      timers.clearInterval(state.calib.timer);
      timers.clearTimeout(state.calib.timer);
      state.calib.timer = null;
    }
    state.calib.pollInFlight = false;
  }
  function openCalibGuide(presetId) {
    if (state.status?.read_only || state.status?.capture_control?.sealed_c) return;
    state.calib.error = "";
    state.calib.errorKey = "";
    const targetPreset = typeof presetId === "string" && CALIB_PRESET_MAP.has(presetId) ? presetId : CURATED_CALIB_PRESET_ID;
    previewPreset(targetPreset);
    navigate("recording");
  }
  async function waitForCalibLiveReady(runId) {
    const deadline = now() + 15000;
    while (!state.destroyed && state.calib.starting && state.calib.runId === runId && now() < deadline) {
      await pollStatus();
      if (state.destroyed || !state.calib.starting || state.calib.runId !== runId) return false;
      if (state.status?.last_error) throw Error(state.status.last_error);
      if (state.status?.running && !state.status?.capture_only) {
        if (state.status?.model?.fonc_enabled === false) throw Object.assign(Error(t("calibWrongModel")), {errorKey: "calibWrongModel"});
        if (state.status?.model?.fonc_enabled === true && state.status?.metrics?.video_fresh) return true;
      }
      await new Promise(resolve => timers.setTimeout(resolve, 150));
    }
    if (state.destroyed || !state.calib.starting || state.calib.runId !== runId) return false;
    if (state.status?.running && state.status?.model?.fonc_enabled === true) return true;
    throw Object.assign(Error(t("noGuideFrames")), {errorKey: "noGuideFrames"});
  }
  async function startCalibration() {
    if (state.calib.active || state.calib.starting || state.busy || state.lora.busyAction || state.status?.personal_lora?.running === true || state.stoppedByUser || get("record-start").disabled) return;
    const preset = currentCalibPreset(state.selectedPreset);
    const runId = ++state.calib.runId;
    state.calib.starting = true;
    state.calib.presetId = preset.id;
    state.calib.error = "";
    state.calib.errorKey = "";
    state.calib.messageKey = "";
    render();
    try {
      const current = view();
      const needsLive = !current.running || state.status?.capture_only || state.status?.source_mode !== "live";
      if (needsLive) {
        const fromLivePreview = current.running && state.status?.source_mode === "live" && state.status?.capture_only === true;
        const lockedTarget = fromLivePreview ? activeTarget() : null;
        const lockedLive = fromLivePreview ? state.status?.active_target : null;
        if (fromLivePreview && !(lockedLive?.session_id && lockedLive?.service_generation)) {
          throw Object.assign(Error(t("contextUnavailable")), {errorKey: "contextUnavailable"});
        }
        if (current.running) {
          await requestJson(fetcher, "/api/stop", {}, 20000);
        }
        const startPayload = {mode: "live"};
        if (fromLivePreview && lockedTarget?.host && lockedLive?.session_id && lockedLive?.service_generation) {
          Object.assign(startPayload, {
            headset_host: lockedTarget.host,
            headset_port: lockedTarget.mouthPort,
            eye_left_port: lockedTarget.leftPort,
            eye_right_port: lockedTarget.rightPort,
            expected_session_id: String(lockedLive.session_id),
            expected_service_generation: String(lockedLive.service_generation),
          });
        } else if (state.dirty) {
          await persistConfig();
        }
        await requestJson(fetcher, "/api/start", startPayload, 60000);
        const ready = await waitForCalibLiveReady(runId);
        if (!ready) return;
      } else if (!state.status?.model?.fonc_enabled) {
        throw Object.assign(Error(t("calibWrongModel")), {errorKey: "calibWrongModel"});
      }
      if (state.destroyed || !state.calib.starting || state.calib.runId !== runId) return;
      await headV2Request("start_plan", preset.planId);
      if (state.destroyed || !state.calib.starting || state.calib.runId !== runId) return;
      const prepSec = Math.min(30, Math.max(2, Number(get("guide-prepare").value || state.calibPrepareSeconds || 3)));
      state.calibPrepareSeconds = prepSec;
      Object.assign(state.calib, {
        active: true, starting: false, paused: false, phase: "prepare",
        presetId: preset.id,
        index: 0, maxIndex: 0, collected: 0,
        prepareTotalMs: prepSec * 1000, prepareRemainingMs: prepSec * 1000,
        automatic: get("guide-mode").value !== "manual",
        error: "", errorKey: "", messageKey: "",
      });
      beginCalibStep(0);
    } catch (e) {
      if (!state.destroyed && state.calib.runId === runId) {
        clearCalibTimer();
        state.calib.active = false;
        state.calib.starting = false;
        state.calib.phase = "idle";
        state.calib.errorKey = e.errorKey || "";
        state.calib.error = e.errorKey ? "" : e.message;
        render();
      }
    }
  }
  function beginCalibStep(index) {
    clearCalibTimer();
    const runId = state.calib.runId;
    state.calib.index = index;
    state.calib.maxIndex = Math.max(state.calib.maxIndex, index);
    state.calib.phase = "prepare";
    state.calib.paused = false;
    state.calib.collected = 0;
    state.calib.error = "";
    state.calib.errorKey = "";
    state.calib.prepareRemainingMs = state.calib.prepareTotalMs;
    state.spoken = null;
    render();
    if (!state.calib.automatic) return;
    const startedAt = now();
    state.calib.timer = timers.setInterval(() => {
      if (state.destroyed || !state.calib.active || state.calib.runId !== runId || state.calib.paused || state.calib.phase !== "prepare") {
        clearCalibTimer();
        return;
      }
      const remaining = Math.max(0, state.calib.prepareTotalMs - (now() - startedAt));
      state.calib.prepareRemainingMs = remaining;
      if (remaining <= 0) {
        clearCalibTimer();
        void beginCalibHold();
      } else {
        render();
      }
    }, 100);
  }
  async function beginCalibHold() {
    if (state.destroyed || !state.calib.active || state.calib.paused) return;
    clearCalibTimer();
    const runId = state.calib.runId;
    const steps = currentCalibPreset().steps;
    const stepIdx = state.calib.index;
    const step = steps[stepIdx];
    if (!step) return;
    state.calib.phase = "hold";
    state.calib.collected = 0;
    state.calib.lastCount = 0;
    state.calib.lastFrameAt = now();
    state.calib.error = "";
    state.calib.errorKey = "";
    render();
    try {
      await headV2Request("step", step.id);
    } catch (e) {
      if (!state.destroyed && state.calib.active && state.calib.runId === runId) {
        await pauseCalibration(e.message);
      }
      return;
    }
    if (state.destroyed || !state.calib.active || state.calib.runId !== runId || state.calib.paused || state.calib.index !== stepIdx) return;
    state.calib.timer = timers.setInterval(async () => {
      if (state.destroyed || !state.calib.active || state.calib.runId !== runId || state.calib.paused || state.calib.phase !== "hold" || state.calib.pollInFlight) return;
      state.calib.pollInFlight = true;
      try {
        const res = await headV2Request("step_status", step.id);
        const count = Number(typeof res === "number" ? res : res?.frames ?? 0);
        if (state.destroyed || !state.calib.active || state.calib.runId !== runId || state.calib.paused || state.calib.index !== stepIdx) return;
        state.calib.collected = Math.min(TONGUE_CALIB_FRAMES, Math.max(0, count));
        if (count > state.calib.lastCount) {
          state.calib.lastCount = count;
          state.calib.lastFrameAt = now();
        }
        if (count >= TONGUE_CALIB_FRAMES) {
          clearCalibTimer();
          if (stepIdx < state.calib.maxIndex) {
            beginCalibStep(state.calib.maxIndex);
          } else if (stepIdx + 1 < steps.length) {
            beginCalibStep(stepIdx + 1);
          } else {
            void finishCalibration();
          }
          return;
        }
        if (typeof res === "object" && res !== null && res.collecting === false) {
          clearCalibTimer();
          void pauseCalibration("", "calibInterrupted");
          return;
        }
        if (now() - state.calib.lastFrameAt >= TONGUE_CALIB_STALL_MS) {
          clearCalibTimer();
          void pauseCalibration("", "calibStalled");
          return;
        }
        render();
      } catch (e) {
        if (!state.destroyed && state.calib.active && state.calib.runId === runId) {
          clearCalibTimer();
          void pauseCalibration(e.message);
        }
      } finally {
        state.calib.pollInFlight = false;
      }
    }, 100);
  }
  async function pauseCalibration(reason = "", errorKey = "") {
    if (!state.calib.active) return;
    clearCalibTimer();
    state.calib.paused = true;
    if (errorKey) {
      state.calib.errorKey = errorKey;
      state.calib.error = "";
    } else if (reason) {
      state.calib.errorKey = "";
      state.calib.error = reason;
    }
    render();
    try { await headV2Request("pause"); } catch {}
  }
  function resumeCalibration() {
    if (!state.calib.active || !state.calib.paused) return;
    state.calib.error = "";
    state.calib.errorKey = "";
    beginCalibStep(state.calib.index);
  }
  async function jumpCalibStep(index) {
    const steps = currentCalibPreset().steps;
    if (!state.calib.active || state.calib.actionInFlight || state.calib.phase === "finishing" || index < 0 || index > state.calib.maxIndex || index >= steps.length) return;
    const runId = state.calib.runId;
    state.calib.actionInFlight = true;
    clearCalibTimer();
    try {
      try { await headV2Request("pause"); } catch {}
      if (!state.destroyed && state.calib.active && state.calib.runId === runId) beginCalibStep(index);
    } finally {
      state.calib.actionInFlight = false;
    }
  }
  async function skipCalibStep() {
    const steps = currentCalibPreset().steps;
    const stepIdx = state.calib.index;
    const step = steps[stepIdx];
    if (!state.calib.active || state.calib.actionInFlight || !step?.skippable || state.calib.phase === "finishing") return;
    const runId = state.calib.runId;
    state.calib.actionInFlight = true;
    clearCalibTimer();
    render();
    try {
      await headV2Request("skip", step.id);
      if (state.destroyed || !state.calib.active || state.calib.runId !== runId) return;
      if (stepIdx < state.calib.maxIndex) {
        beginCalibStep(state.calib.maxIndex);
      } else if (stepIdx + 1 < steps.length) {
        beginCalibStep(stepIdx + 1);
      } else {
        await finishCalibration();
      }
    } catch (e) {
      if (!state.destroyed && state.calib.active && state.calib.runId === runId) await pauseCalibration(e.message);
    } finally {
      state.calib.actionInFlight = false;
      if (!state.destroyed) render();
    }
  }
  const skipCalibRoll = skipCalibStep;
  async function finishCalibration() {
    const runId = state.calib.runId;
    clearCalibTimer();
    state.calib.phase = "finishing";
    render();
    try {
      await headV2Request("finish_plan");
      if (state.destroyed || state.calib.runId !== runId) return;
      state.calib.active = false;
      state.calib.paused = false;
      state.calib.phase = "done";
      state.calib.error = "";
      state.calib.errorKey = "";
      state.calib.messageKey = "calibComplete";
      state.headMessageKey = "headSaved";
      state.spoken = null;
      render();
      if (get("voice-enabled").checked && speech && Utterance) {
        speech.cancel();
        const utterance = new Utterance(t("headSaved"));
        utterance.lang = state.language === "en" ? "en-US" : "zh-CN";
        speech.speak(utterance);
      }
      await pollStatus();
    } catch (e) {
      if (!state.destroyed && state.calib.runId === runId) {
        state.calib.phase = "prepare";
        await pauseCalibration(e.message);
      }
    }
  }
  async function cancelCalibration() {
    state.calib.runId++;
    clearCalibTimer();
    const wasActive = state.calib.active || state.calib.starting;
    state.calib.active = false;
    state.calib.starting = false;
    state.calib.paused = false;
    state.calib.phase = "idle";
    state.calib.error = "";
    state.calib.errorKey = "";
    render();
    if (wasActive && state.status?.model?.fonc_enabled) {
      try { await headV2Request("cancel"); } catch {}
    }
  }
  async function resetPersonalHead() {
    if (state.calib.active || state.calib.starting || state.busy) return;
    if (typeof globalThis.confirm === "function" && !globalThis.confirm(t("calibResetConfirm"))) return;
    try {
      await headV2Request("reset");
      state.headMessageKey = "headRestored";
      state.calib.messageKey = "headRestored";
      state.calib.phase = "idle";
      state.calib.error = "";
      render();
      await pollStatus();
    } catch (e) {
      state.error = e.message;
      render();
    }
  }
  async function resetPersonalHeadGroup() {
    if (state.calib.active || state.calib.starting || state.busy) return;
    const groupId = currentCalibPreset().groupId;
    if (!groupId) return;
    if (typeof globalThis.confirm === "function" && !globalThis.confirm(t("calibResetGroupConfirm"))) return;
    try {
      await headV2Request("reset_group", groupId);
      state.headMessageKey = "headGroupRestored";
      state.calib.messageKey = "headGroupRestored";
      state.calib.phase = "idle";
      state.calib.error = "";
      render();
      await pollStatus();
    } catch (e) {
      state.error = e.message;
      render();
    }
  }
  get("default-download").addEventListener("click", async () => {
    const captureBusy = ["starting", "recording", "stopping"].includes(state.status?.capture_control?.state) || ["recording", "collecting"].includes(state.status?.recording?.state);
    const calibBusy = state.calib.active || state.calib.starting;
    const loraBusyOrRunning = state.status?.personal_lora?.running === true || Boolean(state.lora.busyAction);
    if (state.downloadingDefault || state.pickingModel || calibBusy || loraBusyOrRunning || Boolean(state.busy) || captureBusy || state.status?.capture_control?.sealed_c || state.status?.read_only || state.stoppedByUser) return;
    const mirror = get("default-mirror").value.trim();
    if (mirror) {
      let mirrorValid = false;
      if (!/\s/.test(mirror)) {
        try {
          const parsed = new URL(mirror);
          mirrorValid = (parsed.protocol === "http:" || parsed.protocol === "https:") && Boolean(parsed.hostname);
        } catch {}
      }
      if (!mirrorValid) {
        state.error = "";
        state.errorKey = "invalidMirrorUrl";
        get("model-mirror-box").open = true;
        render();
        get("default-mirror").focus?.();
        return;
      }
    }
    const dlGen = ++state.generation;
    state.downloadingDefault = true;
    state.pickingModel = true;
    state.error = "";
    state.errorKey = "";
    render();
    try {
      // Download and verify first so a failed download never interrupts an active tracking session.
      // Applying model_path via /api/config below stops tracking cleanly only after verification succeeds.
      const path = await requestJson(fetcher, "/api/model/default", {accepted: true, mirror}, 660000);
      if (state.destroyed || dlGen !== state.generation) return;
      const saved = await requestJson(fetcher, "/api/config", {model_path: path}, 20000);
      if (state.destroyed) return;
      state.lora.selectingBaseFromTrain = false;
      state.defaultModelPath = path;
      get("model_path").value = path;
      if (saved) state.config = saved;
      state.headMessageKey = "v24aReady";
      await pollStatus();
    } catch (e) {
      if (!state.destroyed) {
        await pollStatus();
        if (!state.destroyed) state.error = e.message;
      }
    } finally {
      state.downloadingDefault = false;
      state.pickingModel = false;
      if (!state.destroyed) render();
    }
  });
  get("discard-settings").addEventListener("click", () => {
    if (!state.config || state.busy || state.downloadingDefault) return;
    state.dirty = false;
    state.draftCamera = null;
    state.error = "";
    state.errorKey = "";
    applyConfig(state.config);
    if (!state.status?.cymple_relay?.running) {
      const target = activeTarget();
      if (!state.relayLeftManual) {
        state.relayLeftAuto = false;
        get("cymple-left-port").value = String(target.leftPort);
      }
      if (!state.relayRightManual) {
        state.relayRightAuto = false;
        get("cymple-right-port").value = String(target.rightPort);
      }
    }
    render();
  });
  get("head-guide").addEventListener("click", () => openCalibGuide());
  get("lora-guide").addEventListener("click", () => navigate("training"));
  for (const [id, mode] of [["lora-mode-tongue6", "tongue6"], ["lora-mode-curated24", "curated24"], ["lora-mode-all50", "all50"]]) {
    get(id).addEventListener("click", () => { if (!get(id).disabled) { state.lora.mode = mode; state.lora.error = ""; render(); } });
  }
  get("lora-session").addEventListener("change", () => { state.lora.pendingSessionId = ""; state.lora.sessionPath = get("lora-session").value; state.lora.error = ""; render(); });
  get("lora-backend").addEventListener("change", () => { state.lora.backend = get("lora-backend").value; render(); });
  get("lora-go-record").addEventListener("click", openLoraCapture);
  get("lora-refresh").addEventListener("click", () => void refreshPersonalLora({manual: true}));
  get("lora-start").addEventListener("click", () => void startPersonalLora());
  get("lora-cancel").addEventListener("click", () => void cancelPersonalLora());
  get("lora-apply-latest").addEventListener("click", () => {
    const outPath = state.status?.personal_lora?.summary?.out_onnx;
    if (outPath) void applyPersonalModel(outPath, "loraAppliedMsg");
  });
  get("lora-restore-base").addEventListener("click", () => {
    const basePath = state.status?.personal_lora?.active_base_model_path;
    if (basePath) void applyPersonalModel(basePath, "loraRestoredBaseMsg");
  });
  get("lora-go-tracking").addEventListener("click", () => { state.lora.selectingBaseFromTrain = true; navigate("tracking"); });
  get("lora-return-train").addEventListener("click", () => { state.lora.pendingSessionId = state.status?.recording?.session_id || ""; state.lora.error = ""; navigate("training"); });
  get("lora-match-scope").addEventListener("click", () => {
    const chosen = (state.status?.personal_lora?.sessions ?? []).find(s => s.path === state.lora.sessionPath);
    if (chosen?.suggested_mode && !get("lora-match-scope").disabled) {
      state.lora.mode = chosen.suggested_mode;
      state.lora.error = "";
      render();
    }
  });
  get("lora-switch-go-tracking").addEventListener("click", () => navigate("tracking"));
  get("lora-switch-go-diag").addEventListener("click", () => { state.diagView = "expressions"; navigate("diagnostics"); void pollExpressions(); });
  get("lora-error-diag").addEventListener("click", () => { state.diagView = "connection"; navigate("diagnostics"); });
  get("head-reset").addEventListener("click", resetPersonalHead);
  get("calib-reset-group").addEventListener("click", resetPersonalHeadGroup);
  get("calib-reset").addEventListener("click", resetPersonalHead);
  get("model-browse").addEventListener("click", chooseModel);
  get("headset-select").addEventListener("change", () => {
    const device = state.discovered.find(item => `${item.host}:${item.port}` === get("headset-select").value);
    if (device) { get("headset_host").value = device.host; get("headset_port").value = String(device.port); applyDiscoveredEyePorts(device); state.dirty = true; render(); }
    else if (!get("headset-select").value) { get("headset_host").value = ""; state.dirty = true; render(); }
  });
  for (const page of PAGES) get(`nav-${PAGE_NAV[page]}`).addEventListener("click", event => { event.preventDefault(); navigate(page); });
  get("go-diagnostics").addEventListener("click", event => { event.preventDefault(); state.diagView = "expressions"; navigate("diagnostics"); void pollExpressions(); });
  get("settings-go-diagnostics").addEventListener("click", event => { event.preventDefault(); navigate("diagnostics"); void pollExpressions(); });
  get("diag-tab-expressions").addEventListener("click", () => { state.diagView = "expressions"; render(); void pollExpressions(); });
  get("diag-tab-connection").addEventListener("click", () => { state.diagView = "connection"; render(); });
  get("expr-pins-clear").addEventListener("click", clearPins);
  get("expr-pins-reset").addEventListener("click", resetPins);
  get("expr-freeze").addEventListener("click", () => {
    if (get("expr-freeze").disabled) return;
    if (state.exprFrozen) {
      state.exprFrozen = false;
      state.frozenSnapshot = null;
    } else {
      state.exprFrozen = true;
      state.frozenSnapshot = {status: structuredClone(state.status), valid: view().valid && !state.busy};
    }
    render();
    if (!state.exprFrozen) void pollExpressions();
  });
  get("expr-compare-toggle").addEventListener("click", () => { state.exprCompare = !state.exprCompare; render(); });
  get("expr-active-only").addEventListener("click", () => { state.exprActiveOnly = !state.exprActiveOnly; render(); });
  for (const [id, srcKey] of [["expr-src-all", "all"], ["expr-src-native", "native"], ["expr-src-model", "model"]]) {
    get(id).addEventListener("click", () => { state.exprSourceFilter = srcKey; render(); });
  }
  get("expr-search").addEventListener("input", () => { state.exprQuery = get("expr-search").value; render(); });
  for (const id of ["go-capture", "train-go-record", "train-go-review"]) get(id).addEventListener("click", event => {
    event.preventDefault(); navigate("recording"); if (id === "train-go-review") get("review").open = true;
  });
  navigation?.addEventListener("hashchange", hashChanged);
  get("language").addEventListener("change", () => setLanguage(get("language").value));
  get("guide-pause").addEventListener("click", () => {
    if (state.calib.active) return state.calib.paused ? resumeCalibration() : pauseCalibration();
    return record(state.status?.recording?.guide?.paused ? "resume" : "pause");
  });
  get("record-continue").addEventListener("click",()=>selectPreset("continuation"));
  get("guide-select").addEventListener("change",()=>selectStep(Number(get("guide-select").value)));
  for (const [id, delta] of [["guide-prev",-1],["guide-next",1]]) get(id).addEventListener("click",()=>{
    if (!get(id).disabled) return selectStep(Number(get("guide-select").value)+delta);
  });
  for (const [id, fn] of [
    ["save", save], ["stop", stop], ["capture-stop", stop], ["check-update", () => checkUpdates(true)],
    ["update-dismiss", () => { state.updateDismissed = true; render(); }], ["quit-service", quitService],
    ["cymple-relay-start", () => cympleRelay("start")], ["cymple-relay-stop", () => cympleRelay("stop")],
    ["preview-open", () => start("capture", get("preview-camera").value || "mouth", "preview-open")],
    ["capture", () => {
      const useLive = isCalibPreset() && get("model_path").value.trim();
      return start(useLive ? "live" : "capture", useLive ? null : "mouth", "capture");
    }],
    ["replay", () => start("replay")],
    ["record-start", () => isCalibPreset() ? startCalibration() : record("begin")],
    ["record-stop", () => record("stop")],
    ["record-cancel", () => (state.calib.active || state.calib.starting) ? cancelCalibration() : record("cancel")],
    ["train-start", () => train()], ["train-cancel", () => train("cancel")],
    ["guide-ready", () => state.calib.active ? beginCalibHold() : record("ready")],
    ["guide-finish", () => record("finish")],
    ["guide-confirm", () => record("confirm")],
    ["guide-skip", () => state.calib.active ? skipCalibStep() : record("skip")],
  ]) get(id).addEventListener("click", fn);
  const licenseLink = get("reference-license");
  wireExternalLink(licenseLink, licenseLink.getAttribute?.("href") || "https://developers.meta.com/horizon/licenses/oculussdk/");
  for (const id of RELAY_OPTION_IDS) {
    for (const event of ["input", "change"]) {
      get(id).addEventListener(event, () => {
        state.relayDirty = true;
        if (id === "cymple-left-port") { state.relayLeftManual = true; state.relayLeftAuto = false; }
        if (id === "cymple-right-port") { state.relayRightManual = true; state.relayRightAuto = false; }
        state.relayError = ""; state.relayErrorKey = "";
        render();
      });
    }
  }
  get("preview-camera").addEventListener("change", switchCamera);
  for (const id of ["preview-enabled", "record-consent", "person_id", "label-stage",
    "guide-enabled", "guide-mode", "guide-prepare"]) get(id).addEventListener("change", render);
  get("voice-enabled").addEventListener("change", () => {
    try { storage?.setItem(VOICE_ENABLED_KEY, String(get("voice-enabled").checked)); } catch {}
    render();
  });
  for (const id of ["review-confirmed", "reviewer"]) get(id).addEventListener("change", render);
  get("review-load").addEventListener("click", () => loadReviews()); get("review-prev").addEventListener("click", () => loadReviews(Math.max(0, state.reviews.offset-24)));
  get("review-next").addEventListener("click", () => loadReviews(state.reviews.offset+24));
  get("review-select-page").addEventListener("click", () => { for (const [i, row] of get("review-grid").children.entries()) { row.children[0].checked = true; state.reviewSelected.add(state.reviews.samples[i].sample_id); } render(); });
  get("review-proposal").addEventListener("click", () => { if (state.reviewFocus?.prompt_candidate) get("review-targets").value = JSON.stringify(state.reviewFocus.prompt_candidate.labels, null, 2); });
  get("review-apply").addEventListener("click", applyReview);
  get("train-action").addEventListener("change", buildTrainInputs); get("preview").addEventListener("error", () => { state.previewError = true; clearPreview(); render(); });
  get("reference-select").addEventListener("change", () => selectReference(get("reference-select").value));
  get("capture-preset").addEventListener("change",()=>selectPreset(get("capture-preset").value));
  for (const [id, delta] of [["reference-prev", -1], ["reference-next", 1]]) get(id).addEventListener("click", () => {
    const poses = practicePoses(), index = poses.findIndex(pose => pose.id === state.referenceSelected);
    if (!get(id).disabled) selectReference(poses[index+delta].id);
  });
  get("reference-play").addEventListener("click", () => { if (!get("reference-play").disabled && !get("reference-play").hidden) { state.referenceAnimated = !state.referenceAnimated; render(); } });
  for (const id of ["reference-image", "reference-neutral-image", "reference-profile-image"]) get(id).addEventListener("error", () => { state.referenceImageError = true; render(); });
  get("settings-inference").addEventListener("toggle", () => {
    if (!get("settings-inference").open || state.destroyed || state.stoppedByUser) return;
    void requestJson(fetcher, "/api/gpu-adapters", undefined, 4000).then(adapters => {
      if (!state.destroyed && Array.isArray(adapters) && state.status) {
        state.status.gpu_adapters = adapters;
        state.gpuAdaptersKey = "";
        renderGpuAdapters();
      }
    }).catch(() => {});
  });
  async function init() {
    try {
      const savedVoice = storage?.getItem(VOICE_ENABLED_KEY);
      if (savedVoice === "true" || savedVoice === "false") get("voice-enabled").checked = savedVoice === "true";
    } catch {}
    syncTrayLanguage(state.language);
    render();
    await Promise.all([pollStatus(), loadReference(), loadPresets()]);
    if (!state.destroyed) {
      state.visualTimer = timers.setInterval(() => { void reportVisual().catch(error => { state.error = error.message; }); }, 200);
      if (!doc.hidden) {
        startStatusInterval();
        startPreviewLoop();
        void expressionLoop();
      }
      void checkUpdates(false);
      await discover();
    }
  }
  function destroy() {
    state.destroyed = true;
    state.generation++;
    state.calib.runId++;
    clearCalibTimer();
    navigation?.removeEventListener("hashchange", hashChanged);
    doc.removeEventListener?.("visibilitychange", onVisibilityChange);
    speech?.cancel();
    pauseBackgroundLoops();
    timers.clearInterval(state.visualTimer);
    clearPreview();
    revokeReviewUrls();
  }
  return {init, destroy, start, stop, save, record, train, refreshPersonalLora, startPersonalLora, cancelPersonalLora, applyPersonalModel, deletePersonalModel, openLoraCapture, cympleRelay, loadReviews, applyReview, checkUpdates, quitService, readForm, pollStatus, pollExpressions, togglePin, clearPins, resetPins, refreshPreview, reportVisual, setLanguage, selectReference, selectPreset, discover, chooseModel, navigate, openCalibGuide, startCalibration, pauseCalibration, resumeCalibration, jumpCalibStep, skipCalibStep, skipCalibRoll, cancelCalibration, resetPersonalHead, resetPersonalHeadGroup, state, rows, trainInputs, morphControls, morphGroups, exprGroups};
}
if (typeof document !== "undefined") {
  let storage; try { storage = window.localStorage; } catch {}
  const tauriCore = window.__TAURI__?.core;
  const app = createApp(document, {
    storage,
    navigation: window,
    viewer: new URLSearchParams(location.search).get("viewer"),
    languages: navigator.languages ?? [navigator.language],
    ...(tauriCore?.invoke ? {fetch: createTauriFetcher(tauriCore, window.fetch.bind(window)), tauriCore} : {}),
  });
  void app.init();
  window.addEventListener("pagehide", () => app.destroy(), {once: true});
}
