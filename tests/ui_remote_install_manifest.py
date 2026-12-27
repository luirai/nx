"""Inspect real desktop and relay install entry points through headless Chrome."""
from urllib.parse import urljoin
from unittest import main

import ui_remote_mobile_rescan as fixtures


class InstallManifest(fixtures.Rescan):
    def check_manifest(self, page, entry_url, start_url):
        response = page.goto(entry_url)
        self.assertEqual(response.status, 200)
        href = page.locator('link[rel="manifest"]').evaluate('(link)=>link.href')
        self.assertEqual(href, start_url + 'manifest.webmanifest')
        status, content_type, manifest = page.evaluate("""async href=>{
          const response=await fetch(href,{credentials:'omit'});
          return [response.status,response.headers.get('content-type'),await response.json()];
        }""", href)
        self.assertEqual(status, 200)
        self.assertEqual(content_type.split(';')[0], 'application/manifest+json')
        self.assertEqual(urljoin(href, manifest['start_url']), start_url)
        self.assertEqual(urljoin(href, manifest['scope']), start_url)
        session = page.context.new_cdp_session(page)
        result = session.send('Page.getAppManifest')
        self.assertEqual(result['url'], href)
        self.assertEqual(result['errors'], [])
        errors = session.send('Page.getInstallabilityErrors')['installabilityErrors']
        self.assertNotIn('start-url-not-valid', [error['errorId'] for error in errors])
        self.assertFalse(page.context.cookies())

    def test_desktop_manifest(self):
        event = self.host('browser_direct_host')
        origin = event('origin') + '/'
        self.check_manifest(self.browser(), origin + '#fragment', origin)

    def test_relay_slot_manifest(self):
        origin, host, _, pin = self.relay()
        event = self.host('browser_restart_host')
        event('ticket')
        event('ready')
        slot = fixtures.encode(bytes([31]) * 16)
        entry = f'{origin}/h/{host}/{slot}/'
        self.check_manifest(self.browser(pin), entry + '#fragment', entry)


if __name__ == '__main__':
    main(argv=[__file__, '-v', 'InstallManifest.test_desktop_manifest',
               'InstallManifest.test_relay_slot_manifest'])
