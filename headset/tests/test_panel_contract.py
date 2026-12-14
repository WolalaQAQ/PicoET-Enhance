import pathlib
import re
import unittest
import xml.etree.ElementTree as ET

ROOT = pathlib.Path(__file__).resolve().parents[2]
SOURCE = ROOT/'headset/src/dev/pico/etenhance'


class RootlessPanelContract(unittest.TestCase):
    def test_panel_declares_no_privileged_or_network_permissions(self):
        manifest = ET.parse(ROOT/'headset/AndroidManifest.xml')
        self.assertEqual(manifest.getroot().get('package'), 'dev.pico.etenhance')
        self.assertEqual(manifest.findall('uses-permission'), [])
        for path in (ROOT/'headset/src').rglob('*.java'):
            source = path.read_text(encoding='utf-8')
            for forbidden in ('ProcessBuilder', 'Runtime.getRuntime', 'android.net.', 'java.net.', '/data/adb/', '"su"'):
                with self.subTest(path=path, forbidden=forbidden):
                    self.assertNotIn(forbidden, source)

    def test_release_separates_host_checks_from_android_without_visual_studio(self):
        workflow = (ROOT/'.github/workflows/release.yml').read_text(encoding='utf-8')
        native = re.search(r'(?ms)^  test-native:\n(.*?)(?=^  build:)', workflow)[1]
        build = re.search(r'(?ms)^  build:\n(.*?)(?=^  publish:)', workflow)[1]
        self.assertIn('runs-on: ubuntu-24.04', native)
        self.assertIn('-DCMAKE_BUILD_TYPE=Release', native)
        self.assertIn('./artifacts/host-tests/postprocessing_test ', native)
        self.assertIn('ctest --test-dir artifacts/host-tests --output-on-failure', native)
        self.assertIn('needs: test-native', build)
        self.assertIn('./hook/build-hook.ps1', build)
        self.assertIn('-Ndk "$env:ANDROID_HOME/ndk/26.1.10909125"', build)
        self.assertIn('-CmakeBin "$env:ANDROID_HOME/cmake/3.22.1/bin"', build)
        self.assertNotIn('Visual Studio', workflow)
        self.assertNotIn('postprocessing_test.exe', workflow)

    def test_bilingual_resources_match(self):
        values = []
        for directory in ('values', 'values-zh'):
            strings = [item for path in (ROOT/f'headset/res/{directory}').glob('*.xml')
                       for item in ET.parse(path).findall('string')]
            keys = [item.get('name') for item in strings]
            self.assertEqual(len(keys), len(set(keys)))
            values.append(set(keys))
        self.assertEqual(values[0], values[1])
        self.assertGreater(len(values[0]), 300)

    def test_every_native_field_has_one_typed_control_with_matching_bounds_and_default(self):
        native = (ROOT/'hook/src/expression/postprocessing.h').read_text()
        source = (SOURCE/'ProcessingSettings.java').read_text()
        expected = re.findall(r'X\(\w+, "([^"]+)", ([^,]+), ([^,]+), ([^,]+), (true|false)\)', native)
        actual = re.findall(r'new Field\("([^"]+)", "([^"]+)", "([^"]+)", ([^,]+), ([^,]+), ([^,]+), ([^)]+)\)', source)
        self.assertEqual(len(expected), 44)
        self.assertEqual(len(actual), 44)
        self.assertEqual(len({row[0] for row in actual}), 44)
        number = lambda text: float.fromhex(text) if '0x' in text else float(text)
        for (key, initial, low, high, integer), (key2, section, group, initial2, low2, high2, step) in zip(expected, actual):
            with self.subTest(key=key):
                self.assertEqual(key, key2)
                self.assertEqual(tuple(map(number, (initial, low, high))), tuple(map(number, (initial2, low2, high2))))
                self.assertIn(section, ('eye', 'brow', 'mouth', 'tongue'))
                self.assertEqual(integer == 'true', key.endswith('.enabled'))

    @staticmethod
    def resources(directory):
        return {item.get('name'): item.text for path in (ROOT/f'headset/res/{directory}').glob('*.xml')
                for item in ET.parse(path).findall('string')}

    @staticmethod
    def fields():
        return re.findall(r'new Field\("([^"]+)", "([^"]+)", "([^"]+)"', (SOURCE/'ProcessingSettings.java').read_text())

    @staticmethod
    def moments():
        """{movement id: (part, metrics, has a context line)} from Scope and Catalog."""
        scope = (SOURCE/'Scope.java').read_text()
        catalog = (SOURCE/'Catalog.java').read_text()
        ids = re.findall(r'new Moment\("(\w+)"', catalog)
        result = {}
        for sid, part, context, rest in re.findall(r'new Scenario\("(\w+)", "(\w+)", \w+, ([-\w]+), (.*?)\),\n', scope):
            result[sid] = (part, re.findall(r'"(\w+)"', rest), context != '-1')
        assert set(ids) == set(result), (ids, result)
        return result

    def test_every_field_movement_and_step_has_bilingual_text(self):
        moments = self.moments()
        self.assertEqual(len(moments), 15)
        steps = re.findall(r'"(\w+)"', re.search(r'STEPS = \{(.*?)\};', (SOURCE/'Catalog.java').read_text(), re.S)[1])
        self.assertEqual(len(steps), 18)
        for directory in ('values', 'values-zh'):
            resources = self.resources(directory)
            for key, section, group in self.fields():
                label = 'p_'+key.replace('.', '_')
                suffixes = ('', '_hint', '_tech') if key.endswith('.enabled') else ('', '_less', '_more', '_tech')
                for suffix in suffixes:
                    with self.subTest(directory=directory, key=label+suffix):
                        self.assertTrue(resources[label+suffix])
                if not key.endswith('.enabled'):
                    self.assertNotEqual(resources[label+'_less'], resources[label+'_more'])
            for moment, (part, metrics, context) in moments.items():
                for suffix in ('', '_look', '_pro'):
                    with self.subTest(directory=directory, key=f'm_{moment}{suffix}'):
                        self.assertTrue(resources[f'm_{moment}{suffix}'])
                self.assertGreater(len(resources[f'm_{moment}_pro']), 60)
                for metric in metrics:
                    self.assertTrue(resources[f'r_{moment}_{metric}'])
                self.assertEqual(f'ctx_{moment}' in resources, context, moment)
            for group in steps:
                self.assertTrue(resources['step_'+group])
                self.assertTrue(resources['step_'+group+'_hint'])
            for part in ('eye', 'brow', 'mouth', 'tongue'):
                self.assertTrue(resources['part_'+part])
            for page in ('start', 'all', 'guide'):
                self.assertTrue(resources['nav_'+page])
            for preset in ('balanced', 'responsive', 'defaults', 'raw'):
                for suffix in ('', '_hint', '_pro'):
                    self.assertTrue(resources[f'preset_{preset}{suffix}'])

    def test_quoted_names_in_movement_text_exist(self):
        for directory in ('values', 'values-zh'):
            resources = self.resources(directory)
            labels = {resources['p_'+key.replace('.', '_')] for key, section, group in self.fields()}
            labels |= {text for name, text in resources.items()
                       if name.startswith(('m_', 'step_')) and not name.endswith(('_look', '_pro', '_hint'))}
            for name in [n for n in resources if n.endswith('_look')]:
                for quoted in re.findall(r'“([^”]+)”', resources[name]):
                    with self.subTest(directory=directory, name=name, quoted=quoted):
                        self.assertIn(quoted, labels)

    def test_reading_placeholders_match_between_languages(self):
        english, chinese = self.resources('values'), self.resources('values-zh')
        templated = [name for name, text in english.items() if '{0}' in (text or '')]
        self.assertGreaterEqual(len(templated), 8)
        for name in english:
            with self.subTest(name=name):
                self.assertEqual(sorted(set(re.findall(r'\{\d\}', english[name] or ''))),
                                 sorted(set(re.findall(r'\{\d\}', chinese[name] or ''))))

    def test_activity_is_a_settings_form_not_a_multiline_configuration_editor(self):
        source = (SOURCE/'ProcessingActivity.java').read_text()
        for required in ('new Switch(', 'new SeekBar(', 'number.setSingleLine(true)', 'state.canSave()', 'state.canApply()',
                         'Catalog.MOMENTS', 'new ScopeView(', 'Scope.run(', 'field.initial', 'allPage()'):
            self.assertIn(required, source)
        for forbidden in ('TYPE_TEXT_FLAG_MULTI_LINE', 'editor.setText(', 'setMinLines(10)'):
            self.assertNotIn(forbidden, source)

    def test_draft_edits_do_not_submit_module_requests(self):
        source = (SOURCE/'ProcessingActivity.java').read_text()
        edited = re.search(r'private void edited\(\) \{(.*?)\n    \}', source, re.S)[1]
        self.assertNotIn('request(', edited)
        self.assertEqual(re.findall(r'request\("(\w+)"\)', source), ['read', 'write', 'apply'])
        self.assertIn('setOnClickListener(v -> replaceDraft(action))', source)

    def test_fine_arrows_change_the_draft_without_slider_quantization(self):
        source = (SOURCE/'ProcessingActivity.java').read_text()
        arrows = re.search(r'private Button fineButton\(.*?\) \{(.*?)\n    \}', source, re.S)[1]
        for required in ('control(button(', '".decrease"', '".increase"', 'setContentDescription(',
                         '"fine_decrease"', '"fine_increase"', 'field.nudge(current, direction)',
                         'if (next == current) return', 'state.draft.set(field.key, next)', 'edited()',
                         'message(s("blink_order"), true)'):
            self.assertIn(required, arrows)
        for forbidden in ('request(', '.progress(', '.value(', '.saved', '.applied'):
            self.assertNotIn(forbidden, arrows)
        fields = re.search(r'private void fieldControl\(.*?\) \{(.*?)\n    \}', source, re.S)[1]
        self.assertIn('fineButton(field, -1)', fields)
        self.assertIn('fineButton(field, 1)', fields)
        self.assertEqual(fields.count('new LinearLayout.LayoutParams(dp(48), dp(48))'), 2)
        self.assertIn('adjustments.setAlpha(alpha)', fields)
        controls = re.search(r'private void refreshControls\(\) \{(.*?)\n    \}', source, re.S)[1]
        self.assertIn('for (View v : formControls) v.setEnabled(!busy && state.ready())', controls)
        for directory in ('values', 'values-zh'):
            resources = self.resources(directory)
            for name in ('fine_decrease', 'fine_increase'):
                self.assertIn('{0}', resources[name])
                self.assertIn('{1}', resources[name])

    def test_literal_percentages_are_not_android_format_substitutions(self):
        for path in (ROOT/'headset/res').rglob('*.xml'):
            for item in ET.parse(path).findall('string'):
                if '%' in (item.text or ''):
                    self.assertEqual(item.get('formatted'), 'false', (path, item.get('name')))

    def test_view_tags_do_not_use_framework_resource_ids(self):
        for name in ('MainActivity.java', 'ProcessingActivity.java', 'ScopeView.java'):
            self.assertNotIn('setTag(android.R.id.', (SOURCE/name).read_text())

    def test_technical_text_states_formulas_units_and_verified_examples(self):
        for directory in ('values', 'values-zh'):
            resources = self.resources(directory)
            for key, fragments in {'m_gaze_pro': ('exp(', '8.6%', '59.3%', 'Δt'),
                                   'm_raise_pro': ('w²', '36%', '11.2%', 'Q/R', '61.8%', '22.6%', 'Δt'),
                                   'm_blink_raise_pro': ('83 ms', 'q·m'),
                                   'm_lips_pro': ('MouthClose', '0.09', '0.08'),
                                   'm_lips_look': ('MouthClose', 'JawOpen'),
                                   'm_rest_pro': ('JawOpen', '(0.02, 0.06)', '(0, 0.04)', '60 ms'),
                                   'm_subtle_pro': ('CheekPuff', '0.581', '0.867', '1.025'),
                                   'm_talk_pro': ('45.1%', '23.7%', '10.7%', 'JawOpen', 'MouthLeft'),
                                   'm_tongue_out_pro': ('21.7%', '45 ms', 'Δt'),
                                   'm_mixed_pro': ('16:1', '4:1'),
                                   'm_tongue_slight_pro': ('1.05',),
                                   'guide_time_pro': ('24 Hz', '41.7 ms', '21.7%', '45 ms', '1/90 s', '1.5 s')}.items():
                for fragment in fragments:
                    self.assertIn(fragment, resources[key], (directory, key, fragment))

    def plain_keys(self, resources):
        """Strings shown in simple wording: everything except the technical additions."""
        technical = re.compile(r'(_pro|_tech)$|^(state_|hint_|failed|valid|apply_|discard_|draft_|range|blink_order|invalid_|camera_error_)')
        return [name for name in resources if not technical.search(name)]

    def test_plain_wording_leaves_out_formula_notation(self):
        notation = re.compile(r'α|Q/R|w²|exp\(|\blog|24 ?Hz|Kalman|EMA|\br =|Δ|每帧|per frame|θ|β')
        for directory in ('values', 'values-zh'):
            resources = self.resources(directory)
            keys = self.plain_keys(resources)
            self.assertGreater(len(keys), 250)
            for name in keys:
                with self.subTest(directory=directory, name=name):
                    self.assertIsNone(notation.search(resources[name] or ''))

    def test_technical_additions_only_show_in_technical_wording(self):
        lines = (SOURCE/'ProcessingActivity.java').read_text().splitlines()
        uses = 0
        for index, line in enumerate(lines):
            if re.search(r'"_(pro|tech)"|_pro"\)', line):
                uses += 1
                self.assertTrue(any('if (pro' in previous for previous in lines[index-2:index+1]), line)
        self.assertGreaterEqual(uses, 5)

    def test_switching_wording_changes_display_only(self):
        source = (SOURCE/'ProcessingActivity.java').read_text()
        body = re.search(r'private void setWording\(boolean value\) \{(.*?)\n    \}', source, re.S)[1]
        for forbidden in ('state.', 'request(', 'draft', 'profile', 'replaceDraft', 'edited('):
            self.assertNotIn(forbidden, body)
        self.assertIn('buildScreen()', body)
        self.assertIn('putString("wording"', body)
        for tag in ('"mode_simple"', '"mode_pro"'):
            self.assertIn(tag, source)

    def test_movement_charts_are_labelled_as_fixed_interval_examples(self):
        source = (SOURCE/'ProcessingActivity.java').read_text()
        body = re.search(r'private void momentPage\(Catalog.Moment moment\) \{(.*?)\n    \}', source, re.S)[1]
        self.assertIn('s("scope_example")', body)
        self.assertIn('HZ = 90', (SOURCE/'Scope.java').read_text())
        for directory in ('values', 'values-zh'):
            resources = self.resources(directory)
            self.assertIn('90', resources['scope_example'])
            self.assertIn('90', resources['guide_time'])
            self.assertIn('1/90 s', resources['guide_time_pro'])
            for name, text in resources.items():
                if name.startswith(('camera_', 'home_', 'processing_')):
                    continue
                self.assertNotIn('实时', text or '')
                self.assertNotRegex(text or '', r'\blive\b')

    def test_worker_uses_fixed_commands_and_descriptor_relative_mailbox(self):
        worker = (ROOT/'hook/src/picoet-panel.cpp').read_text()
        for required in ('openat(', 'O_NOFOLLOW', 'O_EXCL', 'st.st_uid == uid', 'st.st_nlink == 1',
                         'fchown(', 'fsetxattr(', 'renameat(', '"reload-processing"', 'unsetenv("PICOET_CONTROL_LOCKED")'):
            self.assertIn(required, worker)
        for forbidden in ('system(', 'popen(', '"su"', '"--force"'):
            self.assertNotIn(forbidden, worker)
        self.assertNotIn('kill(', worker)

    def test_home_separates_camera_control_from_the_preserved_tuning_panel(self):
        manifest = ET.parse(ROOT/'headset/AndroidManifest.xml')
        ns = '{http://schemas.android.com/apk/res/android}'
        activities = {node.get(ns+'name'): node for node in manifest.findall('application/activity')}
        self.assertEqual(set(activities), {'.MainActivity'})
        self.assertEqual(activities['.MainActivity'].get(ns+'exported'), 'true')
        home = (SOURCE/'MainActivity.java').read_text()
        for fragment in ('"camera"', '"camera-on"', '"camera-off"',
                         'CameraState.parse(reply[1])', 'camera.enabled', 'camera.clients[i]', 'camera.online',
                         '"/stream.mjpg"', 'cameraHandler.removeCallbacks(cameraPoll)', '"camera_retry_off"',
                         '"camera-results-on"', '"camera-results-off"', 'camera.resultsOnline', 'camera.resultsSupported',
                         '"camera-eyes-on"', '"camera-eyes-off"', 'camera.eyesOnline', 'camera.eyesSupported',
                         '"module"', '"module-status"', '"module-apply"', 'ModuleState.parse(reply[1])'):
            self.assertIn(fragment, home)
        self.assertNotIn('ProcessingSettings', home)
        self.assertEqual(re.findall(r'\b(\w+)\.putInt\("([^"]+)"', home), [('bundle', 'selected_tab')])
        worker = (ROOT/'hook/src/picoet-panel.cpp').read_text()
        for fragment in ('picoet_panel::Lane::Tuning', 'picoet_panel::Lane::Camera', 'picoet_panel::Lane::Module',
                         'parse_for_lane(', 'module + "/bin/picoet-camera"', '"module-status"', '"apply-module"'):
            self.assertIn(fragment, worker)

    def test_home_matches_existing_tuning_panel_styles(self):
        home = (SOURCE/'MainActivity.java').read_text()
        tuning = (SOURCE/'ProcessingActivity.java').read_text()
        self.assertIn('MainActivity extends ProcessingActivity', home)
        for name in ('text', 'surface', 'button', 'card', 'selected'):
            self.assertRegex(tuning, rf'(?m)^    final \w+ {name}\(')
            self.assertNotRegex(home, rf'(?m)^    .* \w+ {name}\(')
        self.assertIn('view.setMinHeight(dp(48))', home)

    def test_peer_tabs_embed_the_original_wide_tuning_layout(self):
        home = (SOURCE/'MainActivity.java').read_text()
        tuning = (SOURCE/'ProcessingActivity.java').read_text()
        self.assertNotIn('startActivity(', home)
        tabs = re.search(r'(?ms)^    private void selectTab\(.*?^    \}', home)[0]
        for fragment in ('processingPage == null', 'processingPage = tuningPanel()', 'pages.addView(processingPage',
                         'modulePage.setVisibility', 'broadcastPage.setVisibility', 'processingPage.setVisibility'):
            self.assertIn(fragment, tabs)
        self.assertNotIn('request(', tabs)
        self.assertNotIn('requestModuleStatus(', tabs)
        self.assertNotIn('enqueueModuleApply(', tabs)
        self.assertIn('putInt("selected_tab", selectedTab)', home)
        self.assertIn('bundle.getInt("selected_tab", TAB_MODULE)', home)
        self.assertIn('wide ? column() : row()', tuning)
        self.assertLess(tuning.index('body.addView(side'), tuning.index('body.addView(host'))
        self.assertNotIn('setContentView(', tuning)

    def test_result_toggles_share_one_card_without_linking_their_policies(self):
        home = (SOURCE/'MainActivity.java').read_text()
        self.assertIn('addSwitchRow(resultsCard, "camera_results_title", resultsToggle', home)
        self.assertIn('addSwitchRow(resultsCard, "camera_eyes_title", eyesToggle', home)
        self.assertIn('resultsToggle.setChecked(supportsResults && camera.resultsEnabled)', home)
        self.assertIn('eyesToggle.setChecked(supportsEyes && camera.eyesEnabled)', home)
        self.assertIn('supportsResults && supportsEyes ? View.VISIBLE : View.GONE', home)

    def test_top_level_tabs_share_the_title_row_instead_of_taking_an_extra_row(self):
        home = (SOURCE/'MainActivity.java').read_text()
        screen = re.search(r'(?ms)^    private void buildScreen\(.*?^    \}', home)[0]
        self.assertEqual(re.findall(r'root\.addView\((\w+)', screen), ['header', 'pages'])
        self.assertIn('header.addView(title', screen)
        self.assertIn('new Button[]{moduleTab, tuningTab, broadcastTab, language}', screen)
        self.assertIn('header.addView(control, params)', screen)
        self.assertIn('control = button(s(label), false)', home)

    def test_module_npu_profiles_match_native_and_have_bilingual_copy(self):
        native = (ROOT/'hook/src/runtime_settings.h').read_text(encoding='utf-8')
        java = (SOURCE/'ModuleState.java').read_text(encoding='utf-8')
        native_profiles = dict(re.findall(r'\{(\d+),\s*"([a-z_]+)"\}', native))
        java_profiles = {name: code for name, code in re.findall(r'PROFILE_CODES\.put\("([a-z_]+)",\s*(\d+)\)', java)}
        self.assertEqual(len(native_profiles), 9)
        self.assertEqual({name: code for code, name in native_profiles.items()}, java_profiles)
        for directory in ('values', 'values-zh'):
            resources = self.resources(directory)
            for name in java_profiles:
                for suffix in ('', '_hint', '_tech'):
                    with self.subTest(directory=directory, name=name, suffix=suffix):
                        self.assertIn(f'module_npu_{name}{suffix}', resources)

    def test_picoet_sh_client_inspection_and_snapshot_guards(self):
        script = (ROOT/'magisk-picoet-enhance/picoet.sh').read_text(encoding='utf-8')
        for fragment in (
            'inspect_clients()',
            'SERVICE_READY=1',
            'CLIENT_STATE=busy',
            'CLIENT_STATE=idle',
            'CLIENT_STATE=unknown',
            '(ET|FT|IPD) algorithm is started|clients\' pid are:',
            'case "$report" in *"$nl"*) return 0 ;; esac',
            'elif [ "$schema" = 5 ]; then',
            'saved.eye_tracking=%s',
            'saved.mouth_tracking=%s',
            'runtime.eye_tracking=%s',
            'runtime.mouth_tracking=%s',
            'picoet.enhance.state',
            'picoet.enhance.eye',
            'picoet.enhance.mouth',
            'MODULE_PAYLOAD=$("$MODDIR/bin/picoet-config" module-check)',
            'apply-module does not accept --force',
            'if ! "$BIN" --save-mode "$MODE" "$REQ_GATE"; then',
            'prev_module_cfg',
        ):
            self.assertIn(fragment, script)
        uninstall = (ROOT/'magisk-picoet-enhance/uninstall.sh').read_text(encoding='utf-8')
        self.assertIn('/data/local/tmp/picoet-eye-tracking', uninstall)
        self.assertIn('/data/local/tmp/picoet-mouth-tracking', uninstall)
        self.assertIn('$state/manual.instance', uninstall)
        self.assertIn('$state/alloc.poll', uninstall)
        activity = (ROOT/'headset/src/dev/pico/etenhance/MainActivity.java').read_text(encoding='utf-8')
        self.assertIn('moduleBothExpressionsOffNotice', activity)
        self.assertIn('moduleDraft.enhanced && !moduleDraft.eyeTracking && !moduleDraft.mouthTracking', activity)
        self.assertIn('module_both_expressions_off_notice', activity)

    def test_camera_switch_is_bundled_opt_in_and_uses_existing_control_lock(self):
        service = (ROOT/'magisk-picoet-enhance/service.sh').read_text()
        self.assertIn('"$MODDIR/bin/picoet-camera" reconcile', service)
        self.assertIn('"$MODDIR/bin/picoet-camera" halt', service)
        self.assertIn('[ "$rc" -eq 7 ]', service)
        installer = (ROOT/'magisk-picoet-enhance/customize.sh').read_text()
        self.assertNotIn('camera.enabled', installer)
        packager = (ROOT/'build-picoet-enhance.ps1').read_text()
        for name in ('picoet-camera', 'ptj_ipc_daemon', 'libpicoet_camera_jpeg.so', 'libptj_source.so', 'licenses/libjpeg-turbo'):
            self.assertIn(name, packager)
        controller = (ROOT/'camera-source/camera_service.cpp').read_text()
        self.assertIn('state_root+"/control.lock"', controller)
        self.assertIn('flock(lock,LOCK_EX)', controller)
        self.assertIn('camera_service::stopped(*c,instance.pid,instance.birth)', controller)
        self.assertNotIn('ctl.restart', controller)
        self.assertNotIn('system(', controller)

    def test_module_bundles_and_starts_its_own_panel(self):
        packager = (ROOT/'build-picoet-enhance.ps1').read_text()
        self.assertIn('system/app/PicoETEnhance', packager)
        self.assertIn('bin\\picoet-panel', packager)
        service = (ROOT/'magisk-picoet-enhance/service.sh').read_text()
        self.assertIn('cmd package list packages -U dev.pico.etenhance', service)
        self.assertIn('"$MODDIR/bin/picoet-panel" "$MODDIR" "$panel_uid"', service)
        installer = (ROOT/'magisk-picoet-enhance/customize.sh').read_text()
        self.assertIn('rm -f /data/system/package_cache/*/PicoETEnhance-*', installer)
        self.assertIn('/data/media/0/Android/data/com.pvr.shortcut/files/.APP_ICON/dev.pico.etenhance_*.png', installer)


if __name__ == '__main__':
    unittest.main()
