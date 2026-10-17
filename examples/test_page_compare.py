import copy
import json
import shutil
import subprocess
import unittest
from unittest.mock import patch
from page_compare import CHROME_HIDDEN_BY, CHROME_SNAPSHOT, compare_snapshots, run


@unittest.skipUnless(shutil.which('node'), 'Node.js required to exercise snapshot JavaScript')
class SnapshotVisibilityTests(unittest.TestCase):
    def hidden_reason(self, styles):
        script = r"""
const fs = require('fs');
const styles = JSON.parse(fs.readFileSync(0, 'utf8'));
let parent = null;
for (let i = styles.length - 1; i >= 0; i--)
  parent = {style: {display: 'block', opacity: '1', visibility: 'visible', ...styles[i]},
            name: `node${i}`, parentElement: parent};
global.getComputedStyle = node => node.style;
const hiddenBy = """ + CHROME_HIDDEN_BY + r""";
console.log(JSON.stringify(hiddenBy(parent, parent.style, node => node.name)));
"""
        result = subprocess.run(['node', '-e', script], input=json.dumps(styles),
                                text=True, capture_output=True, check=True)
        return json.loads(result.stdout)

    def test_contents_opacity_does_not_hide_itself_or_descendants(self):
        self.assertIn(CHROME_HIDDEN_BY, CHROME_SNAPSHOT)
        for styles in ([{'display':'contents', 'opacity':'0'}],
                       [{}, {'display':'contents', 'opacity':'0'}],
                       [{}, {'display':'contents', 'opacity':'0'},
                        {'display':'contents', 'opacity':'0'}]):
            with self.subTest(styles=styles):
                self.assertEqual(self.hidden_reason(styles), '')
                web, chrome = snapshots()
                chrome['elements'][0]['hidden_by'] = self.hidden_reason(styles)
                self.assertFalse(compare_snapshots(web, chrome)['differences'])

    def test_contents_does_not_mask_real_hidden_ancestors(self):
        cases = [([{}, {'display':'contents', 'opacity':'0'}, {'opacity':'0'}],
                  'opacity:0 on node2'),
                 ([{}, {'display':'none', 'opacity':'0'}], 'display:none on node1'),
                 ([{'opacity':'0'}, {'display':'contents', 'opacity':'0'}],
                  'opacity:0 on node0'),
                 ([{'visibility':'hidden'}, {'display':'contents', 'opacity':'0'}],
                  'visibility:hidden')]
        for styles, expected in cases:
            with self.subTest(styles=styles):
                self.assertEqual(self.hidden_reason(styles), expected)
                web, chrome = snapshots()
                chrome['elements'][0]['hidden_by'] = expected
                report = compare_snapshots(web, chrome)
                self.assertEqual(report['differences'][0]['kind'], 'visibility-mismatch')


def snapshots():
    style = dict(display='Block',position='Static',float='None',box_sizing='ContentBox',
        direction='LTR',writing_mode='HorizontalTb',text_align='Start',font_family='Arial',
        flex_direction='Row',flex_wrap='Nowrap',align_items='Stretch',justify_content='FlexStart',
        overflow=['Visible','Visible'],visibility='true',opacity=1.0,font_size=16,
        font_weight='Value(400)',resolved_padding=[0]*4,resolved_margin=[0]*4,
        node_id=42,id='card',tag='div',**{'class':'card','box':{'border':[10,20,100,50]}})
    chrome_style = dict(style,display='block',position='static',float='none',box_sizing='content-box',
        visibility='visible',font_size='16px',font_weight='400')
    colors = {'color':[0,0,0,255],'background':[0,0,0,0]}
    path = 'html:nth-of-type(1) > body:nth-of-type(1) > div:nth-of-type(1)'
    web = {'url':'http://localhost/test','loading':False,'elements':[
        {'path':path,'computed':style,'colors':colors,'image':{}}]}
    chrome = {'url':web['url'],'ready':'complete','fonts':'loaded','viewport':{},'elements':[
        {'path':path,'id':'card','tag':'div','class':'card','computed':chrome_style,
         'colors':colors,'rect':[10,20,100,50],'has_box':True,'transformed':False,'image':None}]}
    return web,chrome


class ComparisonTests(unittest.TestCase):
    def test_raw_snapshot_export_is_opt_in_and_keeps_unchanged_elements(self):
        for include in (False, True):
            web, chrome = snapshots()
            web['ok'] = True
            chrome['viewport'] = {'width':800, 'height':600}
            class Client:
                def raw(self, request):
                    if request['cmd'] == 'compare-snapshot':
                        return web
                    if request['cmd'] == 'viewport':
                        return {'ok':True, 'width':800, 'height':600}
                    if request['cmd'] == 'chrome-eval':
                        return {'ok':True, 'cdp':{'result':{'result':{'value':chrome}}}}
                    raise AssertionError(request)
            report = run(Client(), include_snapshots=include)
            self.assertFalse(report['differences'])
            if include:
                self.assertIs(report['snapshots']['webcore'], web)
                self.assertIs(report['snapshots']['chrome'], chrome)
                self.assertEqual(len(report['snapshots']['webcore']['elements']), 1)
                self.assertEqual(len(report['snapshots']['chrome']['elements']), 1)
                self.assertIn('viewport', report['snapshots']['webcore'])
                json.dumps(report)
            else:
                self.assertNotIn('snapshots', report)

    def test_synced_capture_uses_one_cdp_session_and_reported_device_scale(self):
        web, chrome = snapshots()
        web.update(ok=True, chrome_port=9585)
        viewport = {'ok':True, 'width':800, 'height':600, 'device_scale':2,
                    'scroll_x':10, 'scroll_y':20}
        class Client:
            def raw(self, request):
                if request['cmd'] == 'compare-snapshot':
                    return web
                if request['cmd'] == 'viewport':
                    return viewport
                raise AssertionError('Synced capture must not use a second Chrome session')
        chrome['viewport'] = dict(width=800, height=600, dpr=2, scroll_x=10, scroll_y=20)
        response = {'result':{'result':{'value':chrome}}}
        with patch('debugclient._cdp_ws_url', return_value='ws://127.0.0.1:9585/test'), \
             patch('debugclient._cdp_send_ws_batch', return_value=[{}, {}, {}, response]) as batch:
            report = run(Client(), sync_viewport=True)
        self.assertTrue(report['ok'])
        commands = batch.call_args.args[1]
        self.assertEqual([method for method, _ in commands],
                         ['Emulation.setDeviceMetricsOverride', 'Runtime.evaluate', 'Page.getLayoutMetrics', 'Runtime.evaluate'])
        self.assertEqual(commands[0][1]['deviceScaleFactor'], 2)
        self.assertEqual(commands[0][1]['height'], 600)
        self.assertIn("left:10.0,top:20.0,behavior:'instant'", commands[1][1]['expression'])
        self.assertNotIn('requestAnimationFrame', commands[1][1]['expression'])
        self.assertNotIn('setTimeout', commands[1][1]['expression'])
        self.assertTrue(commands[3][1]['returnByValue'])

    def test_document_scroll_keeps_client_and_legacy_coordinates_distinct(self):
        for chrome_has_client in (False, True):
            with self.subTest(chrome_has_client=chrome_has_client):
                web,chrome = snapshots()
                web['elements'][0]['client_rect'] = [10,20,100,50]
                web['elements'][0]['computed']['box']['border'] = [60,170,100,50]
                chrome['viewport'].update(scroll_x=50,scroll_y=150)
                chrome['elements'][0]['rect'] = [60,170,100,50]
                if chrome_has_client:
                    chrome['elements'][0]['client_rect'] = [10,20,100,50]
                self.assertFalse(compare_snapshots(web,chrome)['differences'])
                del web['elements'][0]['client_rect']
                self.assertFalse(compare_snapshots(web,chrome)['differences'])

    def test_client_rects_compare_scroll_and_transform_geometry(self):
        web,chrome = snapshots()
        web['elements'][0]['computed']['box']['border'] = [10,125,100,50]
        web['elements'][0]['client_rect'] = [10,20,100,50]
        chrome['elements'][0]['transformed'] = True
        self.assertFalse(compare_snapshots(web,chrome)['differences'])
        chrome['elements'][0]['rect'][0] = 30
        changes = compare_snapshots(web,chrome)['differences'][0]['changes']
        self.assertEqual([change['property'] for change in changes], ['geometry.x'])

    def test_unavailable_numeric_style_does_not_abort_comparison(self):
        for raw in ('', 'auto', 'NaN', 'Infinity'):
            with self.subTest(raw=raw):
                web,chrome = snapshots()
                for prop in ('opacity','font_size','font_weight'):
                    chrome['elements'][0]['computed'][prop] = raw
                report = compare_snapshots(web,chrome)
                changes = report['differences'][0]['changes']
                self.assertEqual({x['property'] for x in changes},
                                 {'opacity','font_size','font_weight'})
                self.assertTrue(all('unavailable' in x['interpretation'] for x in changes))

    def test_identical(self):
        report = compare_snapshots(*snapshots())
        self.assertEqual(report['summary']['matched'],1)
        self.assertEqual(report['differences'],[])

    def test_flex_normal_alignment_uses_its_contextual_behavior(self):
        web,chrome = snapshots()
        web['elements'][0]['computed'].update(display='Flex',align_items='Normal',justify_content='Normal')
        chrome['elements'][0]['computed'].update(display='flex',align_items='stretch',justify_content='flex-start')
        self.assertEqual(compare_snapshots(web,chrome)['differences'],[])

    def test_geometry_and_style_are_reported(self):
        web,chrome = snapshots()
        web['elements'][0]['computed']['font_size'] = 24
        chrome['elements'][0]['rect'][2] = 200
        report = compare_snapshots(web,chrome)
        changes = report['differences'][0]['changes']
        self.assertEqual({x['property'] for x in changes},{'font_size','geometry.width'})
        self.assertEqual(report['differences'][0]['node_id'],42)

    def test_tolerance_and_transforms(self):
        web,chrome = snapshots()
        chrome['elements'][0]['rect'][0] += 0.5
        self.assertFalse(compare_snapshots(web,chrome)['differences'])
        self.assertTrue(compare_snapshots(web,chrome,0.1)['differences'])
        chrome['elements'][0]['transformed'] = True
        self.assertFalse(compare_snapshots(web,chrome,0.1)['differences'])

    def test_unique_id_matches_moved_node(self):
        web,chrome = snapshots()
        chrome['elements'][0]['path'] = 'html:nth-of-type(1) > div:nth-of-type(2)'
        self.assertEqual(compare_snapshots(web,chrome)['summary']['matched'],1)

    def test_mismatched_identity_is_not_geometry_error(self):
        web,chrome = snapshots()
        chrome['elements'][0]['id'] = 'other'
        report = compare_snapshots(web,chrome)
        self.assertEqual(report['summary']['matched'],0)
        self.assertEqual({d['kind'] for d in report['differences']}, {'unmatched-webcore','unmatched-chrome'})

    def test_duplicate_ids_do_not_fallback(self):
        web,chrome = snapshots()
        chrome['elements'].append(copy.deepcopy(chrome['elements'][0]))
        for i,e in enumerate(chrome['elements']): e['path'] = f'div:nth-of-type({i+2})'
        self.assertEqual(compare_snapshots(web,chrome)['summary']['matched'],0)

    def test_loading_and_viewport_warnings(self):
        web,chrome = snapshots()
        web['loading'] = True
        web['viewport'] = {'width':800}
        chrome['viewport'] = {'width':1200}
        self.assertEqual(len(compare_snapshots(web,chrome)['warnings']),2)

    def test_unique_ancestor_anchor_survives_parser_path_difference(self):
        web,chrome = snapshots()
        web['elements'][0]['computed']['id'] = ''
        chrome['elements'][0]['id'] = ''
        web['elements'][0]['anchor'] = chrome['elements'][0]['anchor'] = '2|tqdiv:nth-of-type(1)'
        web['elements'][0]['path'] = 'html:nth-of-type(1) > body:nth-of-type(2) > div:nth-of-type(1)'
        self.assertEqual(compare_snapshots(web,chrome)['summary']['matched'],1)

    def test_shared_parent_displacement_is_annotated(self):
        web,chrome = snapshots()
        parent_path = web['elements'][0]['path']
        for snap in (web,chrome):
            child = copy.deepcopy(snap['elements'][0])
            child['path'] += ' > div:nth-of-type(1)'
            if snap is web:
                child['computed']['id'] = 'child'
                child['computed']['node_id'] = 43
            else: child['id'] = 'child'
            snap['elements'].append(child)
        for e in web['elements']: e['computed']['box']['border'][1] += 30
        report = compare_snapshots(web,chrome)
        self.assertEqual(report['differences'][1]['changes'][0]['same_offset_as_parent'],parent_path)
        self.assertEqual(report['summary']['elements_with_independent_differences'],1)

    def test_inserted_sibling_does_not_mismatch_following_content(self):
        web,chrome = snapshots()
        w,c = web['elements'][0],chrome['elements'][0]
        w['computed']['id'] = c['id'] = ''
        w['text'] = c['text'] = 'The same article'
        c['path'] = c['path'].replace('div:nth-of-type(1)','div:nth-of-type(2)')
        extra = copy.deepcopy(c)
        extra['path'] = w['path']; extra['text'] = 'An inserted article'
        chrome['elements'].insert(0,extra)
        result = compare_snapshots(web,chrome)
        self.assertEqual(result['summary']['matched'],1)
        self.assertEqual(result['summary']['match_methods'],{'unique-content':1})
        self.assertEqual(result['differences'][0]['element']['text'],'An inserted article')

    def test_missing_subtree_is_grouped_without_discarding_children(self):
        web,chrome = snapshots()
        web['elements'] = []
        child = copy.deepcopy(chrome['elements'][0])
        child['path'] += ' > img:nth-of-type(1)'
        child['tag'] = 'img'; child['id'] = ''
        chrome['elements'].append(child)
        result = compare_snapshots(web,chrome)
        self.assertEqual(len(result['differences']),2)
        self.assertEqual(len(result['triage']),1)
        self.assertEqual(result['triage'][0]['unmatched_descendants'],1)

    def test_hidden_element_is_not_reported_as_missing(self):
        web,chrome = snapshots()
        web['elements'][0]['hidden_by'] = 'display:none on parent'
        result = compare_snapshots(web,chrome)
        self.assertEqual(result['differences'][0]['kind'],'visibility-mismatch')
        self.assertEqual(result['summary']['matched'],1)

    def test_class_token_order_does_not_change_identity(self):
        web,chrome = snapshots()
        web['elements'][0]['computed']['id'] = chrome['elements'][0]['id'] = ''
        web['elements'][0]['computed']['class'] = 'card selected'
        chrome['elements'][0]['class'] = 'selected card'
        self.assertFalse(compare_snapshots(web,chrome)['differences'])

    def test_text_change_on_identified_element(self):
        web,chrome = snapshots()
        web['elements'][0]['text'] = 'Missing words'
        chrome['elements'][0]['text'] = 'Missing words are here'
        self.assertEqual(compare_snapshots(web,chrome)['differences'][0]['changes'][0]['property'],'text')

    def test_unique_container_and_descendants_survive_parent_path_shift(self):
        web,chrome = snapshots()
        web['elements'][0]['computed']['id'] = chrome['elements'][0]['id'] = ''
        chrome['elements'][0]['path'] = chrome['elements'][0]['path'].replace('body:nth-of-type(1)','body:nth-of-type(2)')
        for snap in (web,chrome):
            child = copy.deepcopy(snap['elements'][0]); child['path'] += ' > span:nth-of-type(1)'
            node = child['computed'] if snap is web else child
            node['tag'] = 'span'; node['class'] = ''
            snap['elements'].append(child)
        report = compare_snapshots(web,chrome)
        self.assertEqual(report['summary']['matched'],2)
        self.assertEqual(report['summary']['match_methods'],{'unique-class-signature':1,'matched-parent-path':1})

    def test_collapse_reports_coverage_gap_not_328_false_visibility_errors(self):
        web,chrome = snapshots()
        web['elements'][0]['computed']['visibility'] = 'false'
        chrome['elements'][0]['computed']['visibility'] = 'collapse'
        report = compare_snapshots(web,chrome)
        self.assertFalse(report['differences'])
        self.assertIn('collapse-specific',report['warnings'][0])


if __name__ == '__main__':
    unittest.main()
