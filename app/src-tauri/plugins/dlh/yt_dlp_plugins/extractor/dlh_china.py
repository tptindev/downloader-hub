"""Downloader Hub extractors for Chinese video sites.

Loaded by yt-dlp through ``--plugin-dirs`` (the app passes this folder).

* DouyinShare  – Douyin (抖音) through the public share page: no cookies, no
                 watermark, up to 1080p. Falls back to yt-dlp's Douyin extractor.
* KuaishouDLH  – Kuaishou (快手) through the mobile share page (yt-dlp has none).
* BiliBili     – override: when bilibili.com answers 412 (anti-bot, common
                 outside China) fall back to the public player APIs.
* TikTok       – override: shop videos (with a cart) have no video link in the
                 web data, only the audio. The video formats then come from
                 TikTok Lite's feed API (unsigned, no cookies).
"""

import json
import random
import re
import time
import urllib.parse
import uuid

from yt_dlp.extractor.bilibili import BiliBiliIE
from yt_dlp.extractor.common import InfoExtractor
from yt_dlp.extractor.tiktok import TikTokIE
from yt_dlp.utils import (
    ExtractorError,
    float_or_none,
    int_or_none,
    traverse_obj,
    url_or_none,
)

MOBILE_UA = (
    'Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X) AppleWebKit/605.1.15 '
    '(KHTML, like Gecko) Version/17.0 Mobile/15E148 Safari/604.1'
)
DESKTOP_UA = (
    'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 '
    '(KHTML, like Gecko) Chrome/131.0 Safari/537.36'
)


def _json_after(webpage, marker):
    """Parse the JSON object assigned right after ``marker`` in a page."""
    m = re.search(re.escape(marker) + r'\s*=\s*(\{.*?\})\s*</script>', webpage, re.S)
    if not m:
        return None
    try:
        return json.loads(m.group(1))
    except ValueError:
        return None


# --------------------------------------------------------------------- Douyin
class DouyinShareIE(InfoExtractor):
    IE_NAME = 'douyin:share'
    IE_DESC = 'Douyin (抖音), no watermark'
    _VALID_URL = r'''(?x)https?://(?:
        (?:www\.)?douyin\.com/(?:video|note)/(?P<id>\d+)|
        (?:www\.)?douyin\.com/[^?#]*\?(?:[^#]*&)?(?:modal_id|vid)=(?P<id2>\d+)|
        (?:www\.)?iesdouyin\.com/share/(?:video|note|slides)/(?P<id3>\d+)|
        (?P<short>v\.douyin\.com/[\w-]+)
    )'''
    _TESTS = [{
        'url': 'https://www.douyin.com/video/6961737553342991651',
        'only_matching': True,
    }]

    def _aweme_id(self, url):
        m = re.match(self._VALID_URL, url)
        vid = m.group('id') or m.group('id2') or m.group('id3')
        if vid:
            return vid
        # Short link: follow the redirect to the share page.
        urlh = self._request_webpage(url, None, 'Resolving short link',
                                     headers={'User-Agent': MOBILE_UA})
        final = urlh.url
        m2 = re.search(r'/(?:video|note|slides)/(\d+)', final) or re.search(r'(?:modal_id|vid)=(\d+)', final)
        if not m2:
            raise ExtractorError(f'Could not find a video id in {final}', expected=True)
        return m2.group(1)

    def _real_extract(self, url):
        aweme_id = self._aweme_id(url)
        webpage = self._download_webpage(
            f'https://www.iesdouyin.com/share/video/{aweme_id}/', aweme_id,
            'Downloading share page', headers={'User-Agent': MOBILE_UA}, fatal=False) or ''
        data = _json_after(webpage, 'window._ROUTER_DATA')
        item = traverse_obj(data, (
            'loaderData', lambda k, _: 'page' in k, 'videoInfoRes', 'item_list', 0, {dict}), get_all=False)
        if not item:
            self.report_warning('Share page had no data, trying the Douyin web extractor (needs cookies)')
            return self.url_result(f'https://www.douyin.com/video/{aweme_id}', 'Douyin', aweme_id)

        author = item.get('author') or {}
        common = {
            'extractor_key': 'Douyin',
            'id': aweme_id,
            'title': (item.get('desc') or '').strip() or f'Douyin {aweme_id}',
            'description': item.get('desc'),
            'uploader': author.get('nickname'),
            'uploader_id': author.get('unique_id') or author.get('short_id'),
            'channel_id': author.get('sec_uid'),
            'timestamp': int_or_none(item.get('create_time')),
            'like_count': traverse_obj(item, ('statistics', 'digg_count', {int_or_none})),
            'comment_count': traverse_obj(item, ('statistics', 'comment_count', {int_or_none})),
            'webpage_url': f'https://www.douyin.com/video/{aweme_id}',
        }

        images = item.get('images') or []
        if images:  # 图文 post: one entry per picture
            entries = []
            for i, img in enumerate(images, 1):
                img_url = traverse_obj(img, ('url_list', -1, {url_or_none}))
                if not img_url:
                    continue
                entries.append({
                    **common,
                    'id': f'{aweme_id}_{i}',
                    'title': f'{common["title"][:80]} ({i})',
                    'formats': [{
                        'url': img_url, 'ext': 'jpg', 'vcodec': 'jpeg', 'acodec': 'none',
                        'width': int_or_none(img.get('width')), 'height': int_or_none(img.get('height')),
                        'http_headers': {'User-Agent': MOBILE_UA},
                    }],
                })
            return self.playlist_result(entries, aweme_id, common['title'])

        video = item.get('video') or {}
        uri = traverse_obj(video, ('play_addr', 'uri')) or traverse_obj(video, ('vid',))
        width, height = int_or_none(video.get('width')), int_or_none(video.get('height'))
        short_side = min(width or 1080, height or 1920)
        formats = []
        for ratio in ('1080p', '720p', '540p'):
            target = int(ratio[:-1])
            if target > max(short_side, 720):
                continue
            scale = target / short_side if short_side else 1
            formats.append({
                'format_id': f'play-{ratio}',
                'url': f'https://aweme.snssdk.com/aweme/v1/play/?video_id={uri}&ratio={ratio}&line=0',
                'ext': 'mp4',
                'vcodec': 'h264',
                'acodec': 'aac',
                'width': round(width * scale) if width else None,
                'height': round(height * scale) if height else None,
                'format_note': 'no watermark',
                'http_headers': {'User-Agent': MOBILE_UA},
            })
        if not formats:
            raise ExtractorError('No video found in this Douyin post', expected=True)

        return {
            **common,
            'formats': formats,
            'duration': float_or_none(video.get('duration'), 1000),
            'thumbnail': traverse_obj(video, ('cover', 'url_list', 0, {url_or_none})),
        }


# ------------------------------------------------------------------- Kuaishou
class KuaishouDLHIE(InfoExtractor):
    IE_NAME = 'kuaishou'
    IE_DESC = 'Kuaishou (快手)'
    _VALID_URL = r'''(?x)https?://(?:
        (?:www\.)?kuaishou\.com/(?:short-video|video)/(?P<id>[\w-]+)|
        (?:v\.m\.)?chenzhongtech\.com/fw/photo/(?P<id2>[\w-]+)|
        (?:m\.)?gifshow\.com/fw/photo/(?P<id3>[\w-]+)|
        v\.kuaishou\.com/fw/photo/(?P<id4>[\w-]+)|
        (?P<short>v\.kuaishou\.com/[\w-]+|(?:www\.)?kuaishou\.com/f/[\w-]+)
    )'''
    _TESTS = [{
        'url': 'https://www.kuaishou.com/short-video/3x43cyvcyph57i4',
        'only_matching': True,
    }]

    def _photo_id(self, url):
        m = re.match(self._VALID_URL, url)
        pid = m.group('id') or m.group('id2') or m.group('id3') or m.group('id4')
        if pid:
            return pid
        urlh = self._request_webpage(url, None, 'Resolving short link', headers={'User-Agent': MOBILE_UA})
        m2 = re.search(r'/(?:fw/photo|short-video|video)/([\w-]+)', urlh.url) or \
            re.search(r'photoId=([\w-]+)', urlh.url)
        if not m2:
            raise ExtractorError(f'Could not find a video id in {urlh.url}', expected=True)
        return m2.group(1)

    def _real_extract(self, url):
        photo_id = self._photo_id(url)
        webpage = self._download_webpage(
            f'https://v.m.chenzhongtech.com/fw/photo/{photo_id}', photo_id,
            headers={'User-Agent': MOBILE_UA})
        state = _json_after(webpage, 'window.INIT_STATE') or {}
        photo = next((v['photo'] for v in state.values()
                      if isinstance(v, dict) and isinstance(v.get('photo'), dict)), None)
        if not photo:
            raise ExtractorError('Kuaishou did not return this video (deleted, private or blocked)', expected=True)

        pw, ph = int_or_none(photo.get('width')), int_or_none(photo.get('height'))

        def size_of(rep):
            w, h = int_or_none(rep.get('width')), int_or_none(rep.get('height'))
            if w and h:
                return w, h
            label = str(rep.get('qualityType') or rep.get('qualityLabel') or '')
            m = re.search(r'(\d{3,4})[pP]', label)
            if pw and ph and m:
                scale = int(m.group(1)) / min(pw, ph)
                return round(pw * scale), round(ph * scale)
            return pw, ph

        formats = []
        for rep in traverse_obj(photo, ('manifest', 'adaptationSet', ..., 'representation', ...)) or []:
            for u in [rep.get('url'), *(rep.get('backupUrl') or [])]:
                if url_or_none(u):
                    formats.append({
                        'format_id': f'{rep.get("qualityType") or rep.get("id") or "mp4"}',
                        'url': u,
                        'ext': 'mp4',
                        'width': size_of(rep)[0],
                        'height': size_of(rep)[1],
                        'tbr': float_or_none(rep.get('avgBitrate')),
                        'vcodec': 'h265' if 'hevc' in str(rep.get('featureP2sp') or rep.get('codecs') or '').lower() else None,
                        'format_note': rep.get('qualityLabel'),
                    })
                    break
        for i, mv in enumerate(photo.get('mainMvUrls') or []):
            if url_or_none(mv.get('url')):
                formats.append({
                    'format_id': f'main-{i}',
                    'url': mv['url'],
                    'ext': 'mp4',
                    'width': int_or_none(photo.get('width')),
                    'height': int_or_none(photo.get('height')),
                    'preference': -1,
                })
        # Picture posts (atlas)
        atlas = traverse_obj(photo, ('ext_params', 'atlas'))
        if not formats and atlas:
            cdn = (atlas.get('cdn') or ['p1.a.yximgs.com'])[0]
            entries = [{
                'extractor_key': 'Kuaishou',
                'id': f'{photo_id}_{i}',
                'title': f'{(photo.get("caption") or photo_id)[:80]} ({i})',
                'formats': [{'url': f'https://{cdn}{path}', 'ext': 'jpg', 'vcodec': 'jpeg', 'acodec': 'none'}],
            } for i, path in enumerate(atlas.get('list') or [], 1)]
            return self.playlist_result(entries, photo_id, photo.get('caption'))
        if not formats:
            raise ExtractorError('No video found in this Kuaishou post', expected=True)

        caption = (photo.get('caption') or '').strip()
        return {
            'extractor_key': 'Kuaishou',
            'id': photo_id,
            'title': caption or f'Kuaishou {photo_id}',
            'description': caption,
            'uploader': photo.get('userName'),
            'uploader_id': photo.get('kwaiId') or str(photo.get('userId') or '') or None,
            'duration': float_or_none(photo.get('duration'), 1000),
            'timestamp': int_or_none(photo.get('timestamp'), 1000),
            'view_count': int_or_none(photo.get('viewCount')),
            'like_count': int_or_none(photo.get('likeCount')),
            'thumbnail': traverse_obj(photo, ('coverUrls', 0, 'url', {url_or_none})),
            'webpage_url': f'https://www.kuaishou.com/short-video/{photo_id}',
            'formats': formats,
            'http_headers': {'User-Agent': MOBILE_UA},
        }


# ------------------------------------------------------------------- Bilibili
class BiliBiliDLHIE(BiliBiliIE, plugin_name='dlh'):
    """yt-dlp's Bilibili extractor, with an API-only fallback when the video
    page is blocked (HTTP 412). Login cookies still give the higher qualities."""

    _API_HEADERS = {'Referer': 'https://www.bilibili.com/', 'User-Agent': DESKTOP_UA}

    def _real_extract(self, url):
        try:
            return super()._real_extract(url)
        except ExtractorError as e:
            if '412' not in str(e) and 'blocked' not in str(e).lower():
                raise
            self.report_warning('Bilibili page is blocked (412); using the player API instead')
            return self._api_extract(url)

    def _api_extract(self, url):
        bvid = self._search_regex(r'(BV[0-9A-Za-z]{10})', url, 'bvid', default=None)
        aid = None if bvid else self._search_regex(r'/av(\d+)', url, 'aid')
        key = {'bvid': bvid} if bvid else {'aid': aid}
        video_id = bvid or f'av{aid}'
        page_no = int_or_none(urllib.parse.parse_qs(urllib.parse.urlparse(url).query).get('p', ['1'])[0]) or 1

        pages = self._download_json(
            'https://api.bilibili.com/x/player/pagelist', video_id, 'Downloading page list',
            query=key, headers=self._API_HEADERS)
        page = traverse_obj(pages, ('data', page_no - 1, {dict})) or traverse_obj(pages, ('data', 0, {dict}))
        if not page:
            raise ExtractorError(f'Bilibili: {pages.get("message") or "video not found"}', expected=True)
        cid = page['cid']

        play = self._download_json(
            'https://api.bilibili.com/x/player/playurl', video_id, 'Downloading play URLs',
            query={**key, 'cid': cid, 'qn': 127, 'fnval': 4048, 'fourk': 1, 'fnver': 0},
            headers=self._API_HEADERS)
        data = play.get('data') or {}
        if play.get('code') != 0 or not data:
            raise ExtractorError(f'Bilibili: {play.get("message") or "no streams"}', expected=True)

        formats = []
        for v in traverse_obj(data, ('dash', 'video', ...)) or []:
            formats.append({
                'format_id': f'{v.get("id")}-{(v.get("codecs") or "").split(".")[0]}',
                'url': v.get('baseUrl') or v.get('base_url'),
                'ext': 'mp4',
                'width': int_or_none(v.get('width')),
                'height': int_or_none(v.get('height')),
                'fps': float_or_none(v.get('frameRate')),
                'tbr': float_or_none(v.get('bandwidth'), 1000),
                'vcodec': v.get('codecs'),
                'acodec': 'none',
                'http_headers': self._API_HEADERS,
                # The CDN answers 403 unless each request asks for a closed byte range.
                'downloader_options': {'http_chunk_size': 10 << 20},
            })
        for a in (traverse_obj(data, ('dash', 'audio', ...)) or []) + \
                (traverse_obj(data, ('dash', 'flac', 'audio', {dict}), default=None) and [data['dash']['flac']['audio']] or []):
            formats.append({
                'format_id': f'audio-{a.get("id")}',
                'url': a.get('baseUrl') or a.get('base_url'),
                'ext': 'm4a',
                'tbr': float_or_none(a.get('bandwidth'), 1000),
                'acodec': a.get('codecs'),
                'vcodec': 'none',
                'http_headers': self._API_HEADERS,
                'downloader_options': {'http_chunk_size': 10 << 20},
            })
        for i, d in enumerate(data.get('durl') or []):
            formats.append({'format_id': f'durl-{i}', 'url': d.get('url'), 'http_headers': self._API_HEADERS,
                            'downloader_options': {'http_chunk_size': 10 << 20}})

        title = page.get('part') or video_id
        if len(pages.get('data') or []) > 1:
            title = f'{video_id} P{page_no} {title}'
        return {
            'id': video_id if page_no == 1 else f'{video_id}_p{page_no}',
            'title': title,
            'duration': float_or_none(page.get('duration')),
            'thumbnail': url_or_none(page.get('first_frame')),
            'webpage_url': f'https://www.bilibili.com/video/{video_id}' + (f'?p={page_no}' if page_no > 1 else ''),
            'formats': formats,
        }


# --------------------------------------------------------------------- TikTok
# TikTok Lite's feed API answers unsigned requests without cookies, and gives
# shop videos the play links the web data leaves out. Only this host answers.
_LITE_HOST = 'api22-normal-c-alisg.tiktokv.com'
_LITE_VERSION = ('35.1.3', '350103', '2023501030')
_LITE_UA = (f'com.ss.android.ugc.tiktok_lite/{_LITE_VERSION[2]} (Linux; U; Android 13; en_US; '
            'Pixel 7; Build/TD1A.220804.031; Cronet/58.0.2991.0)')


class TikTokDLHIE(TikTokIE, plugin_name='dlh'):
    """yt-dlp's TikTok extractor. Shop videos (with a cart) have no video link in
    TikTok's web data, only the audio: the video formats then come from TikTok
    Lite's feed API. Sets ``dlh_shop_video`` when the picture could not be had."""

    def _parse_aweme_video_web(self, aweme_detail, webpage_url, video_id, extract_flat=False):
        self._dlh_shop = False
        info = super()._parse_aweme_video_web(aweme_detail, webpage_url, video_id, extract_flat)
        if self._dlh_shop:
            info['dlh_shop_video'] = True
        return info

    def _extract_web_formats(self, aweme_detail):
        formats = super()._extract_web_formats(aweme_detail)
        if any(f.get('vcodec') != 'none' for f in formats) or aweme_detail.get('imagePost'):
            return formats
        lite = self._lite_formats(str(aweme_detail.get('id') or ''))
        if lite:
            formats.extend(lite)
        elif aweme_detail.get('isECVideo'):
            self._dlh_shop = True
            self.report_warning('TikTok shop video: TikTok did not give the picture, only the audio')
        return formats

    def _lite_item(self, video_id):
        """The video's entry in TikTok Lite's feed, or None (TikTok may answer
        429 or an empty body when asked too often)."""
        for attempt in range(2):
            if attempt:
                time.sleep(3)
            now = time.time()
            query = {
                'aweme_id': video_id,
                'aid': '1340', 'app_name': 'tiktok_lite', 'channel': 'googleplay', 'app_type': 'normal',
                'version_name': _LITE_VERSION[0], 'version_code': _LITE_VERSION[1],
                'build_number': _LITE_VERSION[0], 'ab_version': _LITE_VERSION[0],
                'manifest_version_code': _LITE_VERSION[2], 'update_version_code': _LITE_VERSION[2],
                'device_platform': 'android', 'os': 'android', 'os_api': '29', 'os_version': '13',
                'device_type': 'Pixel 7', 'device_brand': 'Google', 'resolution': '1080*2400', 'dpi': '420',
                'host_abi': 'armeabi-v7a', 'ssmix': 'a', 'is_pad': '0', 'ac': 'wifi', 'ac2': 'wifi5g', 'uoo': '1',
                'language': 'en', 'app_language': 'en', 'locale': 'en', 'region': 'US', 'current_region': 'US',
                'sys_region': 'US', 'carrier_region': 'US', 'op_region': 'US', 'residence': 'US',
                'timezone_name': 'America/New_York', 'timezone_offset': '-14400',
                'device_id': str(random.randint(7_000_000_000_000_000_000, 7_400_000_000_000_000_000)),
                'openudid': uuid.uuid4().hex[:16], 'cdid': str(uuid.uuid4()),
                'ts': str(int(now)), '_rticket': str(int(now * 1000)),
            }
            data = self._download_json(
                f'https://{_LITE_HOST}/aweme/v1/feed/', video_id,
                note='Asking TikTok Lite for the video', errnote='TikTok Lite did not answer',
                query=query, headers={'User-Agent': _LITE_UA, 'Accept': 'application/json'},
                fatal=False, expected_status=429)
            # The feed lists other videos too: take only this one.
            item = next((a for a in traverse_obj(data, ('aweme_list', ..., {dict})) or []
                         if str(a.get('aweme_id')) == video_id), None)
            if item:
                return item
        return None

    def _lite_formats(self, video_id):
        item = video_id and self._lite_item(video_id)
        video = traverse_obj(item, ('video', {dict})) or {}
        formats = []

        def add(addr, format_id, vcodec, tbr=None):
            for url in traverse_obj(addr, ('url_list', ..., {url_or_none})) or []:
                if 'aweme/v1' in url:  # links back to the API, often blocked
                    continue
                formats.append({
                    'format_id': format_id,
                    'format_note': 'TikTok Lite',
                    'url': url,
                    'ext': 'mp4',
                    'vcodec': vcodec,
                    'acodec': 'aac',
                    'width': int_or_none(addr.get('width')),
                    'height': int_or_none(addr.get('height')),
                    'filesize': int_or_none(addr.get('data_size')),
                    'tbr': tbr,
                    'http_headers': {'User-Agent': _LITE_UA},
                })

        # download_addr carries the watermark: left out.
        if video.get('play_addr_bytevc1'):
            add(video['play_addr_bytevc1'], 'lite_h265', 'h265')
        if video.get('play_addr_h264'):
            add(video['play_addr_h264'], 'lite_h264', 'h264')
        elif video.get('play_addr'):
            add(video['play_addr'], 'lite_play', 'h265' if video.get('is_bytevc1') else 'h264')
        for br in traverse_obj(video, ('bit_rate', ..., {dict})) or []:
            add(br.get('play_addr') or {}, f"lite_{br.get('gear_name') or 'br'}",
                'h265' if br.get('is_bytevc1') or br.get('is_h265') else 'h264',
                float_or_none(br.get('bit_rate'), 1000))
        self._remove_duplicate_formats(formats)
        return formats
