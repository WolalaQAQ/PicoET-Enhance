package dev.pico.etenhance;

import android.app.AlertDialog;
import android.os.*;
import android.text.InputType;
import android.text.TextUtils;
import android.view.*;
import android.widget.*;
import java.io.File;
import java.util.*;

/** Three peer tabs; switching never changes a sharing policy, module draft, or tuning draft. */
public final class MainActivity extends ProcessingActivity {
    private static final int TAB_MODULE = 0, TAB_TUNING = 1, TAB_BROADCAST = 2;
    private static final long STATUS_TIMEOUT_MS = 15000L;
    private static final long APPLY_QUEUE_TIMEOUT_MS = 15000L;
    private static final long APPLY_EXEC_TIMEOUT_MS = 65000L;

    private final Handler cameraHandler = new Handler(Looper.getMainLooper());
    private PanelChannel channel, moduleChannel;
    private CameraState camera;
    private ModuleState moduleState;
    private ModuleState.Draft moduleDraft = ModuleState.Draft.defaults();
    private ModuleState.Draft queuedApplyDraft, pendingApplyDraft, pendingVerifyDraft;

    private Switch toggle, resultsToggle, eyesToggle, enhancedToggle, pupilGateToggle, independentEyesToggle, eyeTrackingToggle, mouthTrackingToggle;
    private Button retry, moduleTab, tuningTab, broadcastTab;
    private TextView status, error, resultsStatus, eyesStatus;
    private LinearLayout resultsCard, mouthRow, eyeRow;
    private View resultDivider, modulePage, broadcastPage, processingPage;
    private FrameLayout pages;
    private final TextView[] clients = new TextView[3], addresses = new TextView[3];

    // Module settings views
    private TextView moduleRuntimeStatus, moduleClientStatus, moduleBlockedNotice;
    private TextView modulePupilState, moduleIndepEyesState, moduleEyeTrackingState, moduleMouthTrackingState;
    private TextView moduleBothExpressionsOffNotice;
    private TextView moduleEyeRateNote, moduleMouthRateNote, moduleNpuHint, moduleNpuTech;
    private TextView moduleStateChip, moduleFooterHint, moduleNotice;
    private Button eyeHzValue, mouthHzValue, eyeDec, eyeInc, mouthDec, mouthInc;
    private Button moduleRefreshButton, moduleResetButton, moduleApplyButton;
    private SeekBar eyeHzSlider, mouthHzSlider;
    private LinearLayout featuresCard, presetsCard, ratesCard, eyeRateSection, mouthRateSection, npuCard;
    private final Map<String, LinearLayout> presetTiles = new LinkedHashMap<>();
    private final Map<String, TextView> presetTitles = new LinkedHashMap<>();
    private final Map<String, TextView> presetChecks = new LinkedHashMap<>();
    private final Button[] eyeQuickButtons = new Button[ModuleState.QUICK_RATES.length];
    private final Button[] mouthQuickButtons = new Button[ModuleState.QUICK_RATES.length];
    private final Map<String, Button> npuButtons = new LinkedHashMap<>();
    private final List<View> moduleEnhancementControls = new ArrayList<>();

    private String pending = "", pendingAction = "", issue = "";
    private String moduleStatusPending = "", moduleApplyPending = "";
    private String moduleStatusIssue = "", moduleActionIssue = "", moduleFeedback = "";
    private boolean rendering, moduleRendering, moduleDraftDirty;
    private boolean eyeSliderTracking, mouthSliderTracking, moduleApplyDialogOpen;
    private int selectedTab = TAB_MODULE;
    private long lastStatus, submitted, lastModuleStatus, moduleStatusSubmitted, moduleApplySubmitted;

    private Switch cameraSwitch(String label, String tag) {
        Switch view = new Switch(this);
        view.setContentDescription(s(label));
        view.setMinHeight(dp(48));
        view.setTag(tag);
        tint(view);
        return view;
    }

    @Override public void onCreate(Bundle bundle) {
        super.onCreate(bundle);
        File controlRoot = new File(createDeviceProtectedStorageContext().getFilesDir(), "control");
        channel = new PanelChannel(new File(controlRoot, "camera"), PanelChannel.LANE_CAMERA);
        moduleChannel = new PanelChannel(new File(controlRoot, "module"), PanelChannel.LANE_MODULE);

        pending = preferences.getString("camera_pending", "");
        pendingAction = preferences.getString("camera_action", "");
        if (pendingAction.equals("camera-status")) {
            pending = ""; pendingAction = "";
            preferences.edit().remove("camera_pending").remove("camera_action").apply();
        }
        submitted = SystemClock.elapsedRealtime();

        moduleApplyPending = preferences.getString("module_apply_pending", "");
        moduleApplySubmitted = SystemClock.elapsedRealtime();
        String savedApplyDraft = preferences.getString("module_apply_draft", null);
        if (savedApplyDraft != null) {
            try { pendingApplyDraft = ModuleState.Draft.parse(savedApplyDraft); }
            catch (RuntimeException ignored) { preferences.edit().remove("module_apply_draft").apply(); }
        }
        String savedModuleDraft = preferences.getString("module_draft", null);
        if (savedModuleDraft != null) {
            try {
                moduleDraft = ModuleState.Draft.parse(savedModuleDraft);
                moduleDraftDirty = true;
            } catch (RuntimeException ignored) {
                preferences.edit().remove("module_draft").apply();
            }
        }

        if (bundle != null) {
            String verify = bundle.getString("pending_verify_draft", null);
            if (verify != null) {
                try { pendingVerifyDraft = ModuleState.Draft.parse(verify); }
                catch (RuntimeException ignored) { pendingVerifyDraft = null; }
            }
        }
        buildScreen();
        int restored = bundle != null ? bundle.getInt("selected_tab", TAB_MODULE) : TAB_MODULE;
        selectTab(restored);
    }

    private void buildScreen() {
        LinearLayout root = column();
        LinearLayout header = row();
        header.setPadding(dp(20), dp(12), dp(20), dp(10));
        ImageView logo = new ImageView(this);
        logo.setImageResource(R.mipmap.ic_launcher);
        logo.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
        LinearLayout.LayoutParams logoParams = new LinearLayout.LayoutParams(dp(40), dp(40));
        logoParams.rightMargin = dp(12);
        header.addView(logo, logoParams);
        TextView title = serif("PicoET-Enhance", 23);
        title.setSingleLine(true);
        title.setEllipsize(TextUtils.TruncateAt.END);
        header.addView(title, new LinearLayout.LayoutParams(0, -2, 1));
        moduleTab = titleButton("module_tab", "module_tab");
        tuningTab = titleButton("tuning_tab", "tuning_tab");
        broadcastTab = titleButton("broadcast_tab", "broadcast_tab");
        moduleTab.setOnClickListener(v -> selectTab(TAB_MODULE));
        tuningTab.setOnClickListener(v -> selectTab(TAB_TUNING));
        broadcastTab.setOnClickListener(v -> selectTab(TAB_BROADCAST));
        Button language = titleButton("language", "language");
        language.setContentDescription(s("change_language"));
        language.setOnClickListener(v -> changeLanguage());
        for (Button control : new Button[]{moduleTab, tuningTab, broadcastTab, language}) {
            LinearLayout.LayoutParams params = new LinearLayout.LayoutParams(-2, -2);
            params.leftMargin = control == language ? dp(14) : dp(6);
            header.addView(control, params);
        }
        root.addView(header);
        pages = new FrameLayout(this);
        root.addView(pages, new LinearLayout.LayoutParams(-1, 0, 1));
        modulePage = buildModule();
        pages.addView(modulePage, new FrameLayout.LayoutParams(-1, -1));
        broadcastPage = buildBroadcast();
        pages.addView(broadcastPage, new FrameLayout.LayoutParams(-1, -1));
        setContentView(root);
        render();
        renderModule();
    }

    private Button titleButton(String label, String tag) {
        Button control = button(s(label), false);
        control.setTag(tag);
        control.setTextSize(14);
        control.setSingleLine(true);
        control.setMinWidth(dp(48));
        control.setPadding(dp(10), dp(4), dp(10), dp(4));
        return control;
    }

    private void selectTab(int tab) {
        if (tab < TAB_MODULE || tab > TAB_BROADCAST) tab = TAB_MODULE;
        selectedTab = tab;
        if (tab == TAB_TUNING && processingPage == null) {
            processingPage = tuningPanel();
            pages.addView(processingPage, new FrameLayout.LayoutParams(-1, -1));
        }
        modulePage.setVisibility(tab == TAB_MODULE ? View.VISIBLE : View.GONE);
        broadcastPage.setVisibility(tab == TAB_BROADCAST ? View.VISIBLE : View.GONE);
        if (processingPage != null) processingPage.setVisibility(tab == TAB_TUNING ? View.VISIBLE : View.GONE);
        styleTab(moduleTab, tab == TAB_MODULE);
        styleTab(tuningTab, tab == TAB_TUNING);
        styleTab(broadcastTab, tab == TAB_BROADCAST);
        if (tab == TAB_MODULE) lastModuleStatus = 0;
        if (tab == TAB_BROADCAST) lastStatus = 0;
    }

    private void styleTab(Button tab, boolean active) {
        tab.setSelected(active);
        if (active) selected(tab);
        else { surface(tab, NAV, INSET_LINE); tab.setTextColor(MUTED); }
    }

    // ---- Module Settings tab -------------------------------------------------

    private View buildModule() {
        LinearLayout container = column();
        ScrollView scroll = new ScrollView(this);
        scroll.setClipToPadding(false);
        scroll.setPadding(dp(22), dp(12), dp(24), dp(20));
        LinearLayout content = column();
        scroll.addView(content);
        container.addView(scroll, new LinearLayout.LayoutParams(-1, 0, 1));

        // Card 1: Enhancement switch & runtime status
        LinearLayout statusCard = card(content);
        enhancedToggle = cameraSwitch("module_enhanced_title", "module_enhanced_toggle");
        enhancedToggle.setOnCheckedChangeListener((view, checked) -> {
            if (moduleRendering) return;
            updateModuleDraft(moduleDraft.withEnhanced(checked));
        });
        moduleRuntimeStatus = text("", 14, OK, true);
        moduleRuntimeStatus.setTag("module_runtime_status");
        addSwitchRow(statusCard, "module_enhanced_title", enhancedToggle, moduleRuntimeStatus);
        gap(statusCard, 6);
        moduleClientStatus = text("", 13, MUTED, false);
        moduleClientStatus.setTag("module_client_status");
        statusCard.addView(moduleClientStatus);
        moduleBlockedNotice = text(s("module_blocked_notice"), 13, AMBER, false);
        moduleBlockedNotice.setPadding(0, dp(6), 0, 0);
        moduleBlockedNotice.setVisibility(View.GONE);
        statusCard.addView(moduleBlockedNotice);
        gap(statusCard, 6);
        statusCard.addView(text(s("module_enhanced_hint"), 13, MUTED, false));

        // Card 1b: Core enhancement feature switches (real pupil diameter + independent eyes)
        featuresCard = card(content);
        featuresCard.addView(serif(s("module_features_heading"), 20));
        gap(featuresCard, 6);
        featuresCard.addView(text(s("module_features_hint"), 13, MUTED, false));
        gap(featuresCard, 8);
        pupilGateToggle = cameraSwitch("module_pupil_gate_title", "module_pupil_gate_toggle");
        pupilGateToggle.setOnCheckedChangeListener((view, checked) -> {
            if (moduleRendering) return;
            updateModuleDraft(moduleDraft.withPupilGate(checked));
        });
        modulePupilState = text(s("module_pupil_gate_hint"), 13, MUTED, false);
        addSwitchRow(featuresCard, "module_pupil_gate_title", pupilGateToggle, modulePupilState);
        View featureDivider = divider();
        LinearLayout.LayoutParams divLp = new LinearLayout.LayoutParams(-1, dp(1));
        divLp.topMargin = dp(8);
        divLp.bottomMargin = dp(8);
        featuresCard.addView(featureDivider, divLp);
        independentEyesToggle = cameraSwitch("module_independent_eyes_title", "module_independent_eyes_toggle");
        independentEyesToggle.setOnCheckedChangeListener((view, checked) -> {
            if (moduleRendering) return;
            updateModuleDraft(moduleDraft.withIndependentEyes(checked));
        });
        moduleIndepEyesState = text(s("module_independent_eyes_hint"), 13, MUTED, false);
        addSwitchRow(featuresCard, "module_independent_eyes_title", independentEyesToggle, moduleIndepEyesState);
        View featureDivider2 = divider();
        LinearLayout.LayoutParams divLp2 = new LinearLayout.LayoutParams(-1, dp(1));
        divLp2.topMargin = dp(8);
        divLp2.bottomMargin = dp(8);
        featuresCard.addView(featureDivider2, divLp2);
        eyeTrackingToggle = cameraSwitch("module_eye_tracking_title", "module_eye_tracking_toggle");
        eyeTrackingToggle.setOnCheckedChangeListener((view, checked) -> {
            if (moduleRendering) return;
            updateModuleDraft(moduleDraft.withEyeTracking(checked));
        });
        moduleEyeTrackingState = text(s("module_eye_tracking_hint"), 13, MUTED, false);
        addSwitchRow(featuresCard, "module_eye_tracking_title", eyeTrackingToggle, moduleEyeTrackingState);
        View featureDivider3 = divider();
        LinearLayout.LayoutParams divLp3 = new LinearLayout.LayoutParams(-1, dp(1));
        divLp3.topMargin = dp(8);
        divLp3.bottomMargin = dp(8);
        featuresCard.addView(featureDivider3, divLp3);
        mouthTrackingToggle = cameraSwitch("module_mouth_tracking_title", "module_mouth_tracking_toggle");
        mouthTrackingToggle.setOnCheckedChangeListener((view, checked) -> {
            if (moduleRendering) return;
            updateModuleDraft(moduleDraft.withMouthTracking(checked));
        });
        moduleMouthTrackingState = text(s("module_mouth_tracking_hint"), 13, MUTED, false);
        addSwitchRow(featuresCard, "module_mouth_tracking_title", mouthTrackingToggle, moduleMouthTrackingState);
        moduleBothExpressionsOffNotice = text(s("module_both_expressions_off_notice"), 13, AMBER, false);
        moduleBothExpressionsOffNotice.setTag("module_both_expressions_off_notice");
        moduleBothExpressionsOffNotice.setPadding(0, dp(10), 0, 0);
        moduleBothExpressionsOffNotice.setVisibility(View.GONE);
        featuresCard.addView(moduleBothExpressionsOffNotice);
        moduleEnhancementControls.add(pupilGateToggle);
        moduleEnhancementControls.add(independentEyesToggle);
        moduleEnhancementControls.add(eyeTrackingToggle);
        moduleEnhancementControls.add(mouthTrackingToggle);

        // Card 2: Quick power & rate presets
        presetsCard = card(content);
        presetsCard.addView(serif(s("module_presets_heading"), 20));
        gap(presetsCard, 6);
        presetsCard.addView(text(s("module_presets_hint"), 13, MUTED, false));
        gap(presetsCard, 12);
        boolean wide = widthDp() >= 760;
        LinearLayout presetRow = wide ? row() : column();
        presetRow.setGravity(Gravity.TOP);
        presetsCard.addView(presetRow, new LinearLayout.LayoutParams(-1, -2));
        for (int i = 0; i < ModuleState.PRESETS.length; ++i) {
            final String presetId = ModuleState.PRESETS[i];
            LinearLayout tile = column();
            tile.setTag("module_preset_" + presetId);
            tile.setPadding(dp(16), dp(14), dp(16), dp(14));
            tile.setMinimumHeight(dp(92));
            LinearLayout top = row();
            TextView tileTitle = text(s("module_preset_" + presetId), 16, TEXT, true);
            top.addView(tileTitle, new LinearLayout.LayoutParams(0, -2, 1));
            TextView check = text("✓", 18, ACCENT, true);
            check.setVisibility(View.GONE);
            top.addView(check);
            tile.addView(top);
            gap(tile, 6);
            tile.addView(text(s("module_preset_" + presetId + "_hint"), 13, MUTED, false));
            tile.setOnClickListener(v -> updateModuleDraft(moduleDraft.withPreset(presetId)));
            LinearLayout.LayoutParams lp = wide
                ? new LinearLayout.LayoutParams(0, -1, 1)
                : new LinearLayout.LayoutParams(-1, -2);
            if (i + 1 < ModuleState.PRESETS.length) {
                if (wide) lp.rightMargin = dp(10);
                else lp.bottomMargin = dp(10);
            }
            presetRow.addView(tile, lp);
            presetTiles.put(presetId, tile);
            presetTitles.put(presetId, tileTitle);
            presetChecks.put(presetId, check);
            moduleEnhancementControls.add(tile);
        }

        // Card 3: Eye & mouth tracking target rates
        ratesCard = card(content);
        ratesCard.addView(serif(s("module_rates_heading"), 20));
        gap(ratesCard, 6);
        ratesCard.addView(text(s("module_rates_hint"), 13, MUTED, false));
        gap(ratesCard, 14);
        eyeRateSection = column();
        ratesCard.addView(eyeRateSection, new LinearLayout.LayoutParams(-1, -2));
        buildRateSection(eyeRateSection, true);
        gap(ratesCard, 8);
        moduleEyeRateNote = text("", 12, MUTED, false);
        ratesCard.addView(moduleEyeRateNote);
        gap(ratesCard, 14);
        View rateDivider = divider();
        ratesCard.addView(rateDivider, new LinearLayout.LayoutParams(-1, dp(1)));
        gap(ratesCard, 14);
        mouthRateSection = column();
        ratesCard.addView(mouthRateSection, new LinearLayout.LayoutParams(-1, -2));
        buildRateSection(mouthRateSection, false);
        gap(ratesCard, 8);
        moduleMouthRateNote = text("", 12, MUTED, false);
        ratesCard.addView(moduleMouthRateNote);

        // Card 4: NPU performance profile
        npuCard = card(content);
        npuCard.addView(serif(s("module_npu_heading"), 20));
        gap(npuCard, 6);
        npuCard.addView(text(s("module_npu_hint"), 13, MUTED, false));
        gap(npuCard, 12);
        int cols = wide ? 3 : 2;
        for (int start = 0; start < ModuleState.NPU_PROFILES.length; start += cols) {
            LinearLayout gridRow = row();
            for (int c = 0; c < cols; ++c) {
                int idx = start + c;
                LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(0, -1, 1);
                if (c + 1 < cols) lp.rightMargin = dp(8);
                if (idx < ModuleState.NPU_PROFILES.length) {
                    final String profile = ModuleState.NPU_PROFILES[idx];
                    Button btn = button(s("module_npu_" + profile), false);
                    btn.setTag("module_npu_" + profile);
                    btn.setTextSize(14);
                    btn.setPadding(dp(10), dp(8), dp(10), dp(8));
                    btn.setOnClickListener(v -> updateModuleDraft(moduleDraft.withNpuProfile(profile)));
                    gridRow.addView(btn, lp);
                    npuButtons.put(profile, btn);
                    moduleEnhancementControls.add(btn);
                } else {
                    gridRow.addView(new View(this), lp);
                }
            }
            LinearLayout.LayoutParams rowLp = new LinearLayout.LayoutParams(-1, -2);
            rowLp.bottomMargin = dp(8);
            npuCard.addView(gridRow, rowLp);
        }
        gap(npuCard, 4);
        moduleNpuHint = text("", 13, TEXT, false);
        npuCard.addView(moduleNpuHint);
        gap(npuCard, 4);
        moduleNpuTech = text("", 12, TECH, false);
        moduleNpuTech.setTypeface(MONO);
        moduleNpuTech.setTextIsSelectable(true);
        npuCard.addView(moduleNpuTech);

        // Fixed bottom action bar
        View footerLine = divider();
        container.addView(footerLine, new LinearLayout.LayoutParams(-1, dp(1)));
        LinearLayout footer = column();
        footer.setBackgroundColor(NAV);
        footer.setPadding(dp(20), dp(12), dp(20), dp(14));
        LinearLayout topRow = row();
        moduleStateChip = text("", 14, ACCENT, true);
        moduleStateChip.setTag("module_state_chip");
        topRow.addView(moduleStateChip, new LinearLayout.LayoutParams(0, -2, 1));
        moduleRefreshButton = button(s("module_refresh"), false);
        moduleRefreshButton.setTag("module_refresh");
        moduleRefreshButton.setOnClickListener(v -> {
            moduleActionIssue = "";
            moduleStatusIssue = "";
            moduleFeedback = "";
            lastModuleStatus = 0;
            requestModuleStatus();
        });
        moduleResetButton = button(s("module_reset_defaults"), false);
        moduleResetButton.setTag("module_reset_defaults");
        moduleResetButton.setOnClickListener(v -> updateModuleDraft(ModuleState.Draft.defaults()));
        moduleApplyButton = button(s("apply"), true);
        moduleApplyButton.setTag("module_apply");
        moduleApplyButton.setOnClickListener(v -> confirmModuleApply());
        for (Button b : new Button[]{moduleRefreshButton, moduleResetButton, moduleApplyButton}) {
            LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(-2, -2);
            lp.leftMargin = dp(8);
            topRow.addView(b, lp);
        }
        footer.addView(topRow);
        gap(footer, 4);
        moduleFooterHint = text("", 12, MUTED, false);
        footer.addView(moduleFooterHint);
        moduleNotice = text("", 13, ERROR, false);
        moduleNotice.setTextIsSelectable(true);
        moduleNotice.setTag("module_notice");
        moduleNotice.setPadding(0, dp(4), 0, 0);
        moduleNotice.setVisibility(View.GONE);
        footer.addView(moduleNotice);
        container.addView(footer, new LinearLayout.LayoutParams(-1, -2));

        return container;
    }

    private void buildRateSection(LinearLayout parent, boolean isEye) {
        String prefix = isEye ? "eye" : "mouth";
        LinearLayout header = row();
        header.addView(text(s("module_" + prefix + "_hz_title"), 16, TEXT, true),
            new LinearLayout.LayoutParams(0, -2, 1));
        Button valueBtn = button("", false);
        valueBtn.setTag("module_" + prefix + "_hz_value");
        valueBtn.setTextSize(14);
        valueBtn.setTypeface(MONO);
        valueBtn.setOnClickListener(v -> editRateExact(isEye));
        header.addView(valueBtn);
        parent.addView(header);
        gap(parent, 8);

        LinearLayout chips = row();
        Button[] chipArray = isEye ? eyeQuickButtons : mouthQuickButtons;
        for (int i = 0; i < ModuleState.QUICK_RATES.length; ++i) {
            final int rate = ModuleState.QUICK_RATES[i];
            Button chip = button(fmt("module_hz_value", rate), false);
            chip.setTag("module_" + prefix + "_quick_" + rate);
            chip.setTextSize(13);
            chip.setTypeface(MONO);
            chip.setPadding(dp(8), dp(6), dp(8), dp(6));
            chip.setOnClickListener(v -> updateModuleDraft(isEye
                ? moduleDraft.withEyeHz(rate)
                : moduleDraft.withMouthHz(rate)));
            LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(0, -2, 1);
            if (i + 1 < ModuleState.QUICK_RATES.length) lp.rightMargin = dp(6);
            chips.addView(chip, lp);
            chipArray[i] = chip;
            moduleEnhancementControls.add(chip);
        }
        parent.addView(chips, new LinearLayout.LayoutParams(-1, -2));
        gap(parent, 8);

        LinearLayout adj = row();
        Button dec = button("◀", false);
        dec.setTag("module_" + prefix + "_hz_dec");
        dec.setTextSize(16);
        dec.setPadding(0, 0, 0, 0);
        dec.setOnClickListener(v -> updateModuleDraft(isEye
            ? moduleDraft.withEyeHz(moduleDraft.eyeHz - 1)
            : moduleDraft.withMouthHz(moduleDraft.mouthHz - 1)));
        adj.addView(dec, new LinearLayout.LayoutParams(dp(48), dp(48)));

        SeekBar slider = new SeekBar(this);
        slider.setTag("module_" + prefix + "_hz_slider");
        slider.setMax(ModuleState.MAX_HZ - ModuleState.MIN_HZ);
        tint(slider);
        slider.setOnSeekBarChangeListener(new SeekBar.OnSeekBarChangeListener() {
            @Override public void onProgressChanged(SeekBar bar, int progress, boolean fromUser) {
                if (!fromUser || moduleRendering) return;
                int hz = ModuleState.MIN_HZ + progress;
                updateModuleDraft(isEye ? moduleDraft.withEyeHz(hz) : moduleDraft.withMouthHz(hz));
            }
            @Override public void onStartTrackingTouch(SeekBar bar) {
                if (isEye) eyeSliderTracking = true; else mouthSliderTracking = true;
            }
            @Override public void onStopTrackingTouch(SeekBar bar) {
                if (isEye) eyeSliderTracking = false; else mouthSliderTracking = false;
                renderModule();
            }
        });
        LinearLayout.LayoutParams sliderLp = new LinearLayout.LayoutParams(0, dp(48), 1);
        sliderLp.leftMargin = dp(6);
        sliderLp.rightMargin = dp(6);
        adj.addView(slider, sliderLp);

        Button inc = button("▶", false);
        inc.setTag("module_" + prefix + "_hz_inc");
        inc.setTextSize(16);
        inc.setPadding(0, 0, 0, 0);
        inc.setOnClickListener(v -> updateModuleDraft(isEye
            ? moduleDraft.withEyeHz(moduleDraft.eyeHz + 1)
            : moduleDraft.withMouthHz(moduleDraft.mouthHz + 1)));
        adj.addView(inc, new LinearLayout.LayoutParams(dp(48), dp(48)));
        parent.addView(adj, new LinearLayout.LayoutParams(-1, -2));

        LinearLayout ends = row();
        ends.addView(text("← " + s("module_" + prefix + "_hz_less"), 12, MUTED, false),
            new LinearLayout.LayoutParams(0, -2, 1));
        TextView more = text(s("module_" + prefix + "_hz_more") + " →", 12, MUTED, false);
        more.setGravity(Gravity.END);
        ends.addView(more, new LinearLayout.LayoutParams(0, -2, 1));
        parent.addView(ends);

        moduleEnhancementControls.add(valueBtn);
        moduleEnhancementControls.add(dec);
        moduleEnhancementControls.add(slider);
        moduleEnhancementControls.add(inc);
        if (isEye) {
            eyeHzValue = valueBtn; eyeDec = dec; eyeInc = inc; eyeHzSlider = slider;
        } else {
            mouthHzValue = valueBtn; mouthDec = dec; mouthInc = inc; mouthHzSlider = slider;
        }
    }

    private void editRateExact(boolean isEye) {
        if (isEye ? !moduleDraft.eyeTracking : !moduleDraft.mouthTracking) return;
        int maxAllowed = ModuleState.MAX_HZ;
        int current = isEye ? moduleDraft.eyeHz : moduleDraft.mouthHz;
        int initial = isEye ? ModuleState.DEFAULT_EYE_HZ : ModuleState.DEFAULT_MOUTH_HZ;
        LinearLayout content = column();
        content.setPadding(dp(24), dp(12), dp(24), 0);
        EditText input = new EditText(this);
        input.setSingleLine(true);
        input.setTextColor(TEXT);
        input.setTypeface(MONO);
        input.setInputType(InputType.TYPE_CLASS_NUMBER);
        input.setText(String.valueOf(current));
        input.selectAll();
        content.addView(input);
        content.addView(text(fmt("module_hz_range", ModuleState.MIN_HZ, maxAllowed, initial), 12, MUTED, false));
        AlertDialog dialog = new AlertDialog.Builder(this)
            .setCustomTitle(dialogTitle(s(isEye ? "module_eye_hz_title" : "module_mouth_hz_title")))
            .setView(content)
            .setNegativeButton(s("cancel"), null)
            .setNeutralButton(s("reset_value"), null)
            .setPositiveButton(s("done"), null)
            .create();
        dialog.setOnShowListener(ignored -> {
            dialog.getButton(AlertDialog.BUTTON_NEUTRAL).setOnClickListener(v -> {
                updateModuleDraft(isEye ? moduleDraft.withEyeHz(initial) : moduleDraft.withMouthHz(initial));
                dialog.dismiss();
            });
            dialog.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener(v -> {
                try {
                    int parsed = Integer.parseInt(input.getText().toString().trim());
                    if (parsed < ModuleState.MIN_HZ || parsed > maxAllowed) {
                        input.setError(s("invalid_number"));
                        return;
                    }
                    updateModuleDraft(isEye ? moduleDraft.withEyeHz(parsed) : moduleDraft.withMouthHz(parsed));
                    dialog.dismiss();
                } catch (NumberFormatException bad) {
                    input.setError(s("invalid_number"));
                }
            });
        });
        dialog.show();
    }

    private void updateModuleDraft(ModuleState.Draft next) {
        moduleDraft = next;
        moduleDraftDirty = true;
        moduleActionIssue = "";
        moduleFeedback = "";
        pendingVerifyDraft = null;
        preferences.edit().putString("module_draft", moduleDraft.format()).apply();
        renderModule();
    }

    private void confirmModuleApply() {
        final ModuleState.Draft snapshot = moduleDraft;
        String summary;
        if (!snapshot.enhanced) {
            summary = s("module_apply_summary_off");
        } else {
            String eyeText = snapshot.eyeTracking
                ? fmt("module_feature_on_hz", snapshot.eyeHz)
                : s("module_feature_off");
            String mouthText = snapshot.mouthTracking
                ? fmt("module_feature_on_hz", snapshot.mouthHz)
                : s("module_feature_off");
            summary = fmt("module_apply_summary_on",
                  s(snapshot.pupilGate ? "module_feature_on" : "module_feature_off"),
                  s(snapshot.independentEyes ? "module_feature_on" : "module_feature_off"),
                  eyeText, mouthText,
                  s("module_npu_" + snapshot.npuProfile));
        }
        moduleApplyDialogOpen = true;
        AlertDialog dialog = new AlertDialog.Builder(this)
            .setCustomTitle(dialogTitle(s("apply_confirm")))
            .setMessage(summary + "\n\n" + s("apply_warning"))
            .setNegativeButton(s("cancel"), null)
            .setPositiveButton(s("apply"), (d, w) -> enqueueModuleApply(snapshot))
            .create();
        dialog.setOnDismissListener(d -> moduleApplyDialogOpen = false);
        dialog.show();
    }

    private void enqueueModuleApply(ModuleState.Draft snapshot) {
        moduleActionIssue = "";
        moduleFeedback = "";
        pendingVerifyDraft = null;
        if (!moduleApplyPending.isEmpty()) { renderModule(); return; }
        queuedApplyDraft = snapshot;
        if (moduleStatusPending.isEmpty()) {
            dispatchQueuedModuleApply();
        } else {
            renderModule();
        }
    }

    private void dispatchQueuedModuleApply() {
        if (queuedApplyDraft == null || !moduleApplyPending.isEmpty() || !moduleStatusPending.isEmpty()) return;
        ModuleState.Draft target = queuedApplyDraft;
        queuedApplyDraft = null;
        try {
            moduleApplyPending = moduleChannel.submit("module-apply", target.format());
            pendingApplyDraft = target;
            moduleApplySubmitted = SystemClock.elapsedRealtime();
            preferences.edit()
                .putString("module_apply_pending", moduleApplyPending)
                .putString("module_apply_draft", target.format())
                .apply();
        } catch (Exception exception) {
            moduleActionIssue = exception.getMessage() != null ? exception.getMessage() : "worker_unavailable";
        }
        renderModule();
    }

    private void requestModuleStatus() {
        if (!moduleApplyPending.isEmpty() || queuedApplyDraft != null || !moduleStatusPending.isEmpty()) return;
        try {
            moduleStatusPending = moduleChannel.submit("module-status", "");
            moduleStatusSubmitted = SystemClock.elapsedRealtime();
        } catch (Exception exception) {
            moduleStatusIssue = exception.getMessage() != null ? exception.getMessage() : "worker_unavailable";
            renderModule();
        }
    }

    private void renderModule() {
        if (modulePage == null) return;
        moduleRendering = true;
        boolean applying = !moduleApplyPending.isEmpty() || queuedApplyDraft != null;
        boolean ready = moduleState != null;
        boolean enhancedControlsActive = !applying && ready && moduleDraft.enhanced;

        enhancedToggle.setChecked(moduleDraft.enhanced);
        enhancedToggle.setEnabled(!applying && ready);

        if (!ready) {
            moduleRuntimeStatus.setText(s("module_runtime_loading"));
            moduleRuntimeStatus.setTextColor(MUTED);
            moduleClientStatus.setText("");
            moduleClientStatus.setVisibility(View.GONE);
            moduleBlockedNotice.setVisibility(View.GONE);
        } else {
            if (!moduleState.runtimeServiceReady) {
                moduleRuntimeStatus.setText(s("module_runtime_service_unavailable"));
                moduleRuntimeStatus.setTextColor(AMBER);
            } else if ("ready".equals(moduleState.runtimePhase) && "dual".equals(moduleState.runtimeMode)) {
                String npuLabel = ModuleState.validNpuProfile(moduleState.runtimeNpuProfile)
                    ? s("module_npu_" + moduleState.runtimeNpuProfile)
                    : moduleState.runtimeNpuProfile;
                String eyeStatus = (moduleState.runtimeEyeTracking == 0 || moduleState.runtimeEyeHz == 0)
                    ? s("module_runtime_channel_off")
                    : fmt("module_hz_value", moduleState.runtimeEyeHz);
                String mouthStatus = (moduleState.runtimeMouthTracking == 0 || moduleState.runtimeMouthHz == 0)
                    ? s("module_runtime_channel_off")
                    : fmt("module_hz_value", moduleState.runtimeMouthHz);
                moduleRuntimeStatus.setText(fmt("module_runtime_ready", eyeStatus, mouthStatus, npuLabel));
                moduleRuntimeStatus.setTextColor(OK);
            } else if ("ready".equals(moduleState.runtimePhase)) {
                moduleRuntimeStatus.setText(s("module_runtime_ready_other"));
                moduleRuntimeStatus.setTextColor(AMBER);
            } else if (!moduleState.saved.enhanced && "unmapped".equals(moduleState.runtimePhase)) {
                moduleRuntimeStatus.setText(s("module_runtime_stock"));
                moduleRuntimeStatus.setTextColor(MUTED);
            } else {
                int keyId = id("module_runtime_" + moduleState.runtimePhase);
                moduleRuntimeStatus.setText(keyId != 0 ? s("module_runtime_" + moduleState.runtimePhase) : moduleState.runtimePhase);
                moduleRuntimeStatus.setTextColor("failed".equals(moduleState.runtimePhase) || "unsafe".equals(moduleState.runtimePhase)
                    ? ERROR : AMBER);
            }
            if (moduleState.isBusy()) {
                moduleClientStatus.setText(moduleState.runtimeClients > 0
                    ? fmt("module_clients_busy", moduleState.runtimeClients)
                    : s("module_clients_busy_generic"));
                moduleClientStatus.setTextColor(AMBER);
                moduleClientStatus.setVisibility(View.VISIBLE);
            } else if ("idle".equals(moduleState.runtimeClientState)) {
                moduleClientStatus.setText(s("module_clients_idle"));
                moduleClientStatus.setTextColor(MUTED);
                moduleClientStatus.setVisibility(View.VISIBLE);
            } else {
                moduleClientStatus.setText(s("module_clients_unknown"));
                moduleClientStatus.setTextColor(AMBER);
                moduleClientStatus.setVisibility(View.VISIBLE);
            }
            moduleBlockedNotice.setVisibility(moduleState.runtimeBlocked ? View.VISIBLE : View.GONE);
        }

        float cardAlpha = enhancedControlsActive ? 1f : .45f;
        featuresCard.setAlpha(cardAlpha);
        presetsCard.setAlpha(cardAlpha);
        ratesCard.setAlpha(cardAlpha);
        npuCard.setAlpha(cardAlpha);
        pupilGateToggle.setChecked(moduleDraft.pupilGate);
        independentEyesToggle.setChecked(moduleDraft.independentEyes);
        eyeTrackingToggle.setChecked(moduleDraft.eyeTracking);
        mouthTrackingToggle.setChecked(moduleDraft.mouthTracking);
        boolean bothExpressionsOff = moduleDraft.enhanced && !moduleDraft.eyeTracking && !moduleDraft.mouthTracking;
        moduleBothExpressionsOffNotice.setVisibility(bothExpressionsOff ? View.VISIBLE : View.GONE);
        for (View v : moduleEnhancementControls) v.setEnabled(enhancedControlsActive);

        String matchedPreset = moduleDraft.matchingPreset();
        for (String presetId : ModuleState.PRESETS) {
            boolean active = presetId.equals(matchedPreset);
            LinearLayout tile = presetTiles.get(presetId);
            surface(tile, active ? SELECTED : RAISED, active ? ACCENT : RAISED_LINE);
            presetTitles.get(presetId).setTextColor(active ? ACCENT_SOFT : TEXT);
            presetChecks.get(presetId).setVisibility(active ? View.VISIBLE : View.GONE);
        }

        boolean eyeControlsActive = enhancedControlsActive && moduleDraft.eyeTracking;
        boolean mouthControlsActive = enhancedControlsActive && moduleDraft.mouthTracking;
        independentEyesToggle.setEnabled(eyeControlsActive);
        independentEyesToggle.setAlpha(moduleDraft.eyeTracking ? 1f : .45f);
        eyeRateSection.setAlpha(moduleDraft.eyeTracking ? 1f : .45f);
        mouthRateSection.setAlpha(moduleDraft.mouthTracking ? 1f : .45f);
        boolean eyeChanged = ready && (moduleState.saved.eyeTracking != moduleDraft.eyeTracking
            || (moduleDraft.eyeTracking && moduleState.saved.eyeHz != moduleDraft.eyeHz));
        boolean mouthChanged = ready && (moduleState.saved.mouthTracking != moduleDraft.mouthTracking
            || (moduleDraft.mouthTracking && moduleState.saved.mouthHz != moduleDraft.mouthHz));
        eyeHzValue.setText(moduleDraft.eyeTracking
            ? fmt("module_hz_value", moduleDraft.eyeHz)
            : s("module_channel_off_value"));
        eyeHzValue.setTextColor(eyeChanged ? AMBER : (moduleDraft.eyeTracking ? ACCENT : MUTED));
        eyeHzValue.setEnabled(eyeControlsActive);
        mouthHzValue.setText(moduleDraft.mouthTracking
            ? fmt("module_hz_value", moduleDraft.mouthHz)
            : s("module_channel_off_value"));
        mouthHzValue.setTextColor(mouthChanged ? AMBER : (moduleDraft.mouthTracking ? ACCENT : MUTED));
        mouthHzValue.setEnabled(mouthControlsActive);
        int fullRange = ModuleState.MAX_HZ - ModuleState.MIN_HZ;
        if (mouthHzSlider.getMax() != fullRange) mouthHzSlider.setMax(fullRange);
        if (!eyeSliderTracking) eyeHzSlider.setProgress(moduleDraft.eyeHz - ModuleState.MIN_HZ);
        if (!mouthSliderTracking) mouthHzSlider.setProgress(moduleDraft.mouthHz - ModuleState.MIN_HZ);
        eyeHzSlider.setEnabled(eyeControlsActive);
        mouthHzSlider.setEnabled(mouthControlsActive);
        eyeDec.setEnabled(eyeControlsActive && moduleDraft.eyeHz > ModuleState.MIN_HZ);
        eyeInc.setEnabled(eyeControlsActive && moduleDraft.eyeHz < ModuleState.MAX_HZ);
        mouthDec.setEnabled(mouthControlsActive && moduleDraft.mouthHz > ModuleState.MIN_HZ);
        mouthInc.setEnabled(mouthControlsActive && moduleDraft.mouthHz < ModuleState.MAX_HZ);

        for (int i = 0; i < ModuleState.QUICK_RATES.length; ++i) {
            int rate = ModuleState.QUICK_RATES[i];
            eyeQuickButtons[i].setEnabled(eyeControlsActive);
            eyeQuickButtons[i].setAlpha(moduleDraft.eyeTracking ? 1f : .35f);
            styleTab(eyeQuickButtons[i], moduleDraft.eyeTracking && moduleDraft.eyeHz == rate);
            mouthQuickButtons[i].setEnabled(mouthControlsActive);
            mouthQuickButtons[i].setAlpha(moduleDraft.mouthTracking ? 1f : .35f);
            styleTab(mouthQuickButtons[i], moduleDraft.mouthTracking && moduleDraft.mouthHz == rate);
        }
        moduleEyeRateNote.setVisibility(moduleDraft.eyeTracking ? View.GONE : View.VISIBLE);
        if (!moduleDraft.eyeTracking) {
            moduleEyeRateNote.setText(fmt("module_eye_disabled_note", moduleDraft.eyeHz));
        }
        moduleMouthRateNote.setText(moduleDraft.mouthTracking
            ? s("module_rates_independent_note")
            : fmt("module_mouth_disabled_note", moduleDraft.mouthHz));

        for (Map.Entry<String, Button> entry : npuButtons.entrySet()) {
            styleTab(entry.getValue(), entry.getKey().equals(moduleDraft.npuProfile));
        }
        moduleNpuHint.setText(s("module_npu_" + moduleDraft.npuProfile + "_hint"));
        moduleNpuTech.setText(s("module_npu_" + moduleDraft.npuProfile + "_tech"));

        boolean synced = ready && moduleState.matchesRuntime(moduleDraft) && moduleDraft.equals(moduleState.saved);
        boolean slowApply = !moduleApplyPending.isEmpty()
            && SystemClock.elapsedRealtime() - moduleApplySubmitted > APPLY_QUEUE_TIMEOUT_MS;
        if (applying) {
            moduleStateChip.setText(s("state_waiting"));
            moduleStateChip.setTextColor(ACCENT);
            moduleFooterHint.setText(s(slowApply ? "module_hint_waiting_slow" : "module_hint_waiting"));
        } else if (pendingVerifyDraft != null) {
            moduleStateChip.setText(s("module_state_verifying"));
            moduleStateChip.setTextColor(ACCENT);
            moduleFooterHint.setText(s("module_apply_verifying"));
        } else if (!ready) {
            moduleStateChip.setText(s("state_connecting"));
            moduleStateChip.setTextColor(MUTED);
            moduleFooterHint.setText(s("module_runtime_loading"));
        } else if (synced) {
            moduleStateChip.setText(s("module_state_synced"));
            moduleStateChip.setTextColor(OK);
            moduleFooterHint.setText(s("module_hint_synced"));
        } else if (moduleDraft.equals(moduleState.saved)) {
            moduleStateChip.setText(s("module_state_pending_apply"));
            moduleStateChip.setTextColor(AMBER);
            moduleFooterHint.setText(s("module_hint_modified"));
        } else {
            moduleStateChip.setText(s("module_state_modified"));
            moduleStateChip.setTextColor(AMBER);
            moduleFooterHint.setText(s("module_hint_modified"));
        }

        moduleRefreshButton.setEnabled(!applying);
        moduleResetButton.setEnabled(!applying && ready && !moduleDraft.equals(ModuleState.Draft.defaults()));
        moduleResetButton.setAlpha(moduleResetButton.isEnabled() ? 1f : .4f);
        boolean canApply = !applying && ready && !moduleState.isBusy() && (!synced || moduleState.runtimeBlocked);
        moduleApplyButton.setEnabled(canApply);
        moduleApplyButton.setAlpha(canApply ? 1f : .4f);

        String shownError = !moduleActionIssue.isEmpty() ? moduleActionIssue : moduleStatusIssue;
        String noticeText;
        if (!shownError.isEmpty()) {
            noticeText = formatModuleError(shownError);
            moduleNotice.setTextColor(ERROR);
        } else {
            noticeText = moduleFeedback;
            moduleNotice.setTextColor(OK);
        }
        moduleNotice.setText(noticeText);
        moduleNotice.setVisibility(noticeText.isEmpty() ? View.GONE : View.VISIBLE);

        moduleRendering = false;
    }

    private String formatModuleError(String raw) {
        if (raw.contains("tracking clients connected")) return s("module_error_clients_busy");
        int keyId = id("module_error_" + raw);
        if (keyId != 0) return s("module_error_" + raw);
        return s("failed") + " " + raw;
    }

    // ---- LAN Broadcast tab ---------------------------------------------------

    private View buildBroadcast() {
        ScrollView scroll = new ScrollView(this);
        scroll.setClipToPadding(false);
        scroll.setPadding(dp(22), dp(12), dp(24), dp(20));
        LinearLayout content = column();
        scroll.addView(content);

        LinearLayout transport = card(content);
        toggle = cameraSwitch("camera_title", "camera_toggle");
        toggle.setOnCheckedChangeListener((view, checked) -> { if (!rendering) request(checked ? "camera-on" : "camera-off"); });
        status = text("", 14, ACCENT, true);
        status.setTag("camera_state");
        addSwitchRow(transport, "camera_title", toggle, status);
        gap(transport, 8);
        transport.addView(text(s("camera_privacy"), 13, AMBER, false));
        error = text("", 13, ERROR, false);
        error.setTextIsSelectable(true);
        error.setTag("camera_error");
        transport.addView(error);
        retry = button("", false);
        retry.setTag("camera_retry");
        retry.setOnClickListener(v -> request(camera.enabled ? "camera-on" : "camera-off"));
        transport.addView(retry);

        resultsCard = card(content);
        resultsCard.setTag("camera_results_group");
        resultsCard.addView(serif(s("camera_results_heading"), 20));
        gap(resultsCard, 6);
        resultsCard.addView(text(s("camera_results_hint"), 14, MUTED, false));
        resultsToggle = cameraSwitch("camera_results_title", "camera_results_toggle");
        resultsToggle.setOnCheckedChangeListener((view, checked) -> { if (!rendering) request(checked ? "camera-results-on" : "camera-results-off"); });
        resultsStatus = text("", 13, MUTED, false);
        mouthRow = addSwitchRow(resultsCard, "camera_results_title", resultsToggle, resultsStatus);
        resultDivider = divider();
        resultsCard.addView(resultDivider, new LinearLayout.LayoutParams(-1, dp(1)));
        eyesToggle = cameraSwitch("camera_eyes_title", "camera_eyes_toggle");
        eyesToggle.setOnCheckedChangeListener((view, checked) -> { if (!rendering) request(checked ? "camera-eyes-on" : "camera-eyes-off"); });
        eyesStatus = text("", 13, MUTED, false);
        eyeRow = addSwitchRow(resultsCard, "camera_eyes_title", eyesToggle, eyesStatus);

        LinearLayout cameras = card(content);
        cameras.addView(serif(s("camera_images_heading"), 20));
        gap(cameras, 10);
        boolean wide = widthDp() >= 760;
        LinearLayout streams = wide ? row() : column();
        streams.setGravity(Gravity.TOP);
        cameras.addView(streams);
        for (int i : new int[]{1, 2, 0}) {
            String name = CameraState.STREAMS[i];
            LinearLayout lane = column();
            lane.addView(text(s("camera_" + name), 16, TEXT, true));
            gap(lane, 4);
            clients[i] = text("", 13, MUTED, false);
            clients[i].setTag("camera_clients_" + name);
            lane.addView(clients[i]);
            addresses[i] = text("", 13, TECH, false);
            addresses[i].setTypeface(MONO);
            addresses[i].setTextIsSelectable(true);
            addresses[i].setTag("camera_url_" + name);
            lane.addView(addresses[i]);
            LinearLayout.LayoutParams params = wide ? new LinearLayout.LayoutParams(0, -2, 1) : new LinearLayout.LayoutParams(-1, -2);
            if (i != 0) { if (wide) params.rightMargin = dp(12); else params.bottomMargin = dp(12); }
            streams.addView(lane, params);
        }
        return scroll;
    }

    private LinearLayout addSwitchRow(LinearLayout parent, String label, Switch control, TextView state) {
        LinearLayout item = row();
        item.setPadding(0, dp(6), 0, dp(6));
        item.setMinimumHeight(dp(64));
        LinearLayout copy = column();
        TextView name = text(s(label), 16, TEXT, false);
        name.setTypeface(MEDIUM);
        copy.addView(name);
        gap(copy, 4);
        copy.addView(state);
        item.addView(copy, new LinearLayout.LayoutParams(0, -2, 1));
        item.addView(control);
        parent.addView(item, new LinearLayout.LayoutParams(-1, -2));
        return item;
    }

    private void render() {
        rendering = true;
        toggle.setChecked(camera != null && camera.enabled);
        toggle.setEnabled(camera != null && pending.isEmpty());
        String phase = pendingAction.equals("camera-on") ? "starting"
            : pendingAction.equals("camera-off") ? "stopping"
            : camera == null ? "loading" : camera.state;
        status.setText(s("camera_state_" + phase));
        boolean supportsResults = camera != null && camera.resultsSupported;
        boolean supportsEyes = camera != null && camera.eyesSupported;
        resultsCard.setVisibility(supportsResults || supportsEyes ? View.VISIBLE : View.GONE);
        mouthRow.setVisibility(supportsResults ? View.VISIBLE : View.GONE);
        eyeRow.setVisibility(supportsEyes ? View.VISIBLE : View.GONE);
        resultDivider.setVisibility(supportsResults && supportsEyes ? View.VISIBLE : View.GONE);
        resultsToggle.setChecked(supportsResults && camera.resultsEnabled);
        resultsToggle.setEnabled(supportsResults && pending.isEmpty());
        if (supportsResults) {
            String resultKey = pendingAction.startsWith("camera-results-") ? "updating"
                : camera.resultsOnline ? (camera.resultsEnabled ? "on" : "pending_off")
                : camera.resultsEnabled ? "pending_on" : "off";
            resultsStatus.setText(s("camera_results_" + resultKey).replace("{0}", String.valueOf(camera.resultsClients)));
        }
        eyesToggle.setChecked(supportsEyes && camera.eyesEnabled);
        eyesToggle.setEnabled(supportsEyes && pending.isEmpty());
        if (supportsEyes) {
            String resultKey = pendingAction.startsWith("camera-eyes-") ? "updating"
                : camera.eyesOnline ? (camera.eyesEnabled ? "on" : "pending_off")
                : camera.eyesEnabled ? "pending_on" : "off";
            eyesStatus.setText(s("camera_results_" + resultKey).replace("{0}", String.valueOf(camera.eyesClients)));
        }
        for (int i = 0; i < 3; ++i) {
            clients[i].setText(camera == null ? "—" : s("camera_clients").replace("{0}", String.valueOf(camera.clients[i])));
            addresses[i].setText(camera != null && camera.online && !camera.address.isEmpty()
                ? "http://" + camera.address + ":" + (45681 + i) + "/stream.mjpg"
                : s("camera_url_unavailable"));
        }
        String detail = !issue.isEmpty() ? issue : camera == null ? "" : camera.error;
        if (!pending.isEmpty() && SystemClock.elapsedRealtime() - submitted > 15000)
            detail = pendingAction.equals("camera-status") ? "worker_unavailable" : "operation_wait";
        error.setText(id("camera_error_" + detail) != 0 ? s("camera_error_" + detail) : detail);
        error.setVisibility(detail.isEmpty() ? View.GONE : View.VISIBLE);
        retry.setVisibility(camera != null && camera.state.equals("error") ? View.VISIBLE : View.GONE);
        retry.setEnabled(pending.isEmpty());
        retry.setText(s(camera != null && camera.enabled ? "camera_retry_on" : "camera_retry_off"));
        rendering = false;
    }

    private void request(String action) {
        if (!pending.isEmpty()) { render(); return; }
        try {
            pending = channel.submit(action, "");
            pendingAction = action;
            submitted = SystemClock.elapsedRealtime();
            if (!action.equals("camera-status"))
                preferences.edit().putString("camera_pending", pending).putString("camera_action", action).apply();
        } catch (Exception exception) { issue = exception.getMessage(); }
        render();
    }

    private final Runnable cameraPoll = new Runnable() {
        @Override public void run() {
            pollCamera();
            pollModule();
            cameraHandler.postDelayed(this, 500);
        }
    };

    private void pollCamera() {
        try {
            if (!pending.isEmpty()) {
                String[] reply = channel.response(pending);
                if (reply != null) {
                    pending = ""; pendingAction = ""; lastStatus = SystemClock.elapsedRealtime();
                    preferences.edit().remove("camera_pending").remove("camera_action").apply();
                    try { camera = CameraState.parse(reply[1]); issue = ""; }
                    catch (RuntimeException invalid) { camera = null; issue = "worker_unavailable"; }
                } else if (SystemClock.elapsedRealtime() - submitted > 15000 &&
                           (pendingAction.equals("camera-status") || !channel.requestQueued())) {
                    issue = pendingAction.equals("camera-status") ? "worker_unavailable" : "operation_wait";
                    pending = ""; pendingAction = ""; lastStatus = SystemClock.elapsedRealtime();
                    preferences.edit().remove("camera_pending").remove("camera_action").apply();
                }
                render();
            } else if (selectedTab == TAB_BROADCAST && SystemClock.elapsedRealtime() - lastStatus >= 2000) {
                request("camera-status");
            }
        } catch (Exception exception) {
            error.setText(exception.getMessage());
            error.setVisibility(View.VISIBLE);
        }
    }

    private void pollModule() {
        try {
            long now = SystemClock.elapsedRealtime();
            if (!moduleApplyPending.isEmpty()) {
                String[] reply = moduleChannel.response(moduleApplyPending);
                if (reply != null) {
                    ModuleState.Draft applied = pendingApplyDraft;
                    moduleApplyPending = "";
                    pendingApplyDraft = null;
                    lastModuleStatus = 0;
                    preferences.edit().remove("module_apply_pending").remove("module_apply_draft").apply();
                    if (!reply[0].equals("0")) {
                        moduleActionIssue = reply[1].trim().isEmpty() ? "worker_unavailable" : reply[1].trim();
                    } else {
                        invalidateAppliedProcessing();
                        moduleActionIssue = "";
                        pendingVerifyDraft = applied;
                        moduleFeedback = s("module_apply_verifying");
                    }
                    renderModule();
                    requestModuleStatus();
                    return;
                }
                long elapsed = now - moduleApplySubmitted;
                if (elapsed > APPLY_QUEUE_TIMEOUT_MS && moduleChannel.cancelQueued(moduleApplyPending)) {
                    moduleApplyPending = "";
                    pendingApplyDraft = null;
                    preferences.edit().remove("module_apply_pending").remove("module_apply_draft").apply();
                    moduleActionIssue = "worker_unavailable";
                    renderModule();
                    return;
                }
                if (elapsed > APPLY_EXEC_TIMEOUT_MS && !moduleChannel.requestQueued()) {
                    moduleApplyPending = "";
                    pendingApplyDraft = null;
                    lastModuleStatus = 0;
                    preferences.edit().remove("module_apply_pending").remove("module_apply_draft").apply();
                    moduleActionIssue = "operation_wait";
                    renderModule();
                    requestModuleStatus();
                    return;
                }
                if (elapsed > APPLY_QUEUE_TIMEOUT_MS) renderModule();
                return;
            }

            if (!moduleStatusPending.isEmpty()) {
                String[] reply = moduleChannel.response(moduleStatusPending);
                if (reply != null) {
                    moduleStatusPending = "";
                    lastModuleStatus = now;
                    if (!reply[0].equals("0")) {
                        moduleState = null;
                        moduleStatusIssue = reply[1].trim().isEmpty() ? "worker_unavailable" : reply[1].trim();
                    } else {
                        try {
                            moduleState = ModuleState.parse(reply[1]);
                            moduleStatusIssue = "";
                            if (pendingVerifyDraft != null) {
                                if (moduleState.matchesApplied(pendingVerifyDraft)) {
                                    pendingVerifyDraft = null;
                                    moduleDraftDirty = false;
                                    moduleDraft = moduleState.saved;
                                    preferences.edit().remove("module_draft").apply();
                                    moduleFeedback = s("module_apply_done");
                                } else if ("failed".equals(moduleState.runtimePhase) || "unsafe".equals(moduleState.runtimePhase)) {
                                    pendingVerifyDraft = null;
                                    moduleFeedback = "";
                                    moduleActionIssue = moduleState.runtimePhase;
                                }
                            } else if (!moduleDraftDirty) {
                                moduleDraft = moduleState.saved;
                            } else if (moduleState.matchesApplied(moduleDraft)) {
                                moduleDraftDirty = false;
                                preferences.edit().remove("module_draft").apply();
                            }
                        } catch (RuntimeException invalid) {
                            moduleState = null;
                            moduleStatusIssue = "worker_unavailable";
                        }
                    }
                    renderModule();
                    if (queuedApplyDraft != null) dispatchQueuedModuleApply();
                    return;
                }
                if (now - moduleStatusSubmitted > STATUS_TIMEOUT_MS) {
                    moduleChannel.cancelQueued(moduleStatusPending);
                    moduleStatusPending = "";
                    lastModuleStatus = now;
                    moduleState = null;
                    moduleStatusIssue = "worker_unavailable";
                    renderModule();
                    if (queuedApplyDraft != null) dispatchQueuedModuleApply();
                }
                return;
            }

            if (queuedApplyDraft != null) {
                dispatchQueuedModuleApply();
                return;
            }
            if ((selectedTab == TAB_MODULE || pendingVerifyDraft != null)
                && !moduleApplyDialogOpen && now - lastModuleStatus >= 2000) {
                requestModuleStatus();
            }
        } catch (Exception exception) {
            moduleStatusIssue = exception.getMessage() != null ? exception.getMessage() : "worker_unavailable";
            renderModule();
        }
    }

    @Override protected void onSaveInstanceState(Bundle bundle) {
        bundle.putInt("selected_tab", selectedTab);
        if (pendingVerifyDraft != null) bundle.putString("pending_verify_draft", pendingVerifyDraft.format());
        super.onSaveInstanceState(bundle);
    }

    @Override protected void onResume() {
        super.onResume();
        lastStatus = 0;
        lastModuleStatus = 0;
        cameraHandler.post(cameraPoll);
    }

    @Override protected void onPause() {
        cameraHandler.removeCallbacks(cameraPoll);
        super.onPause();
    }
}
