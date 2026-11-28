import unittest

from software_present_probe import loaded_page_title, verify_sample_viewport


class FakeClient:
    def __init__(self, tabs, headings=()):
        self.tabs = tabs
        self.headings = headings

    def raw(self, command):
        assert command == {"cmd": "tabs"}
        return self.tabs

    def text(self, selector):
        return self.headings if selector == "h2" else ["connection refused"]


class LoadedPageTests(unittest.TestCase):
    def test_rejects_late_native_resize_or_stale_presented_frame(self):
        window = {"ok": True, "scale": 2, "physical_size": [3200, 2000]}
        capture = {"width": 3200, "height": 2000}
        verify_sample_viewport(window, capture, 2, [3200, 2000])
        for changed, captured in [
            ({**window, "physical_size": [3840, 2410]}, capture),
            (window, {"width": 3840, "height": 2410}),
            ({**window, "scale": 1}, capture),
            ({**window, "ok": False}, capture),
        ]:
            with self.assertRaisesRegex(RuntimeError, "viewport changed"):
                verify_sample_viewport(changed, captured, 2, [3200, 2000])

    def test_uses_active_tab_title_not_rendered_title(self):
        client = FakeClient({"ok": True, "tabs": [
            {"active": False, "title": "Load error"},
            {"active": True, "title": "SAP Community"},
        ]})
        self.assertEqual(loaded_page_title(client, "http://localhost/page"), "SAP Community")

    def test_rejects_error_title_or_generated_error_heading(self):
        for title, headings in [("Load error", ()), ("", ("Could not load http://localhost/page",))]:
            client = FakeClient({"ok": True, "tabs": [{"active": True, "title": title}]}, headings)
            with self.assertRaisesRegex(RuntimeError, "navigation failed"):
                loaded_page_title(client, "http://localhost/page")

    def test_missing_tab_response_is_not_success(self):
        for tabs in [{"ok": False}, {"ok": True, "tabs": []}]:
            with self.assertRaisesRegex(RuntimeError, "cannot authenticate"):
                loaded_page_title(FakeClient(tabs), "about:blank")


if __name__ == "__main__":
    unittest.main()
