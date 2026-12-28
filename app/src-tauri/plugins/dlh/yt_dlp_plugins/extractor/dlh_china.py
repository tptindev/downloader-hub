"""Downloader Hub extractors for Chinese video sites.

Loaded by yt-dlp through ``--plugin-dirs`` (the app passes this folder).

* DouyinShare  – Douyin (抖音) through the public share page: no cookies, no
                 watermark, up to 1080p. Falls back to yt-dlp's Douyin extractor.
* KuaishouDLH  – Kuaishou (快手) through the mobile share page (yt-dlp has none).
* BiliBili     – override: when bilibili.com answers 412 (anti-bot, common
                 outside China) fall back to the public player APIs.
* TikTok       – override: shop videos (with a cart) have no video link in the
                 web data, only the audio. The browser extension sends the MP4
                 links its player loaded (file in DLH_TIKTOK_HINTS); the one
                 whose length matches the video is added as a format.
"""

import json
import os
import re
import struct
import urllib.parse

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
_MP4_CODECS = {'avc1': 'h264', 'avc3': 'h264', 'hvc1': 'h265', 'hev1': 'h265', 'av01': 'av01'}


def _mp4_boxes(buf, start, end):
    i = start
    while i + 8 <= end:
        size, kind = struct.unpack('>I4s', buf[i:i + 8])
        head = 8
        if size == 1:
            if i + 16 > end:
                return
            size, head = struct.unpack('>Q', buf[i + 8:i + 16])[0], 16
        elif size == 0:
            size = end - i
        if size < head:
            return
        yield kind, i + head, min(i + size, end)
        i += size


def _mp4_info(data):
    """Duration and tracks of an MP4 from its first bytes (``moov`` comes first
    in TikTok's files). Returns ``{duration, video: {codec, w, h} | None, audio}``."""
    out = {'duration': None, 'video': None, 'audio': False}

    def walk(start, end, track):
        for kind, a, b in _mp4_boxes(data, start, end):
            if kind in (b'mdia', b'minf', b'stbl'):
                walk(a, b, track)
            elif kind == b'tkhd' and b - a >= 84:
                w, h = struct.unpack('>II', data[b - 8:b])
                track['w'], track['h'] = w >> 16, h >> 16
            elif kind == b'hdlr' and b - a >= 12:
                track['type'] = data[a + 8:a + 12]
            elif kind == b'stsd' and b - a >= 16:
                track['codec'] = data[a + 12:a + 16].decode('latin-1')

    for kind, s, e in _mp4_boxes(data, 0, len(data)):
        if kind != b'moov':
            continue
        for k, a, b in _mp4_boxes(data, s, e):
            if k == b'mvhd' and b - a >= 20:
                if data[a] == 1 and b - a >= 32:
                    scale, length = struct.unpack('>IQ', data[a + 20:a + 32])
                else:
                    scale, length = struct.unpack('>II', data[a + 12:a + 20])
                if scale:
                    out['duration'] = length / scale
            elif k == b'trak':
                track = {}
                walk(a, b, track)
                if track.get('type') == b'vide':
                    out['video'] = track
                elif track.get('type') == b'soun':
                    out['audio'] = True
    return out


def _tiktok_hint(video_id):
    path = os.environ.get('DLH_TIKTOK_HINTS')
    if not path or not video_id:
        return None
    try:
        with open(path, encoding='utf-8-sig') as f:
            return (json.load(f) or {}).get(str(video_id))
    except (OSError, ValueError):
        return None


class TikTokDLHIE(TikTokIE, plugin_name='dlh'):
    """yt-dlp's TikTok extractor. For shop videos, whose web data hides the
    video, adds the link the browser played (sent by the extension). Sets
    ``dlh_shop_video`` when the picture could not be had."""

    _PLAYED_HEADERS = {'Referer': 'https://www.tiktok.com/'}
    _HEAD_BYTES = 512 * 1024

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
        shop = bool(aweme_detail.get('isECVideo'))
        played = self._played_format(aweme_detail)
        if played:
            formats.append(played)
        elif shop:
            self._dlh_shop = True
            self.report_warning(
                'TikTok shop video: TikTok only gives the audio to links. Open the video in the '
                'browser and use the Downloader Hub button there to get the picture.')
        return formats

    def _played_format(self, aweme_detail):
        video_id = str(aweme_detail.get('id') or '')
        hint = _tiktok_hint(video_id)
        if not hint:
            return None
        # The played links only answer with the browser's tiktok.com cookies.
        for c in hint.get('cookies') or []:
            if c.get('name') and c.get('domain'):
                self._set_cookie(
                    c['domain'], c['name'], c.get('value') or '',
                    expire_time=int_or_none(c.get('expirationDate')),
                    path=c.get('path') or '/', secure=bool(c.get('secure')))
        want = int_or_none(traverse_obj(aweme_detail, ('video', 'duration')))
        for url in hint.get('urls') or []:
            if not url_or_none(url):
                continue
            urlh = self._request_webpage(
                url, video_id, 'Checking a link played in the browser', fatal=False,
                headers={**self._PLAYED_HEADERS, 'Range': f'bytes=0-{self._HEAD_BYTES - 1}'})
            if not urlh:
                continue
            try:
                data = urlh.read(self._HEAD_BYTES)
            except Exception:
                continue
            info = _mp4_info(data)
            video = info['video']
            if not video:
                continue
            if want and (info['duration'] is None or abs(info['duration'] - want) > 1.5):
                continue
            size = self._search_regex(r'/(\d+)\s*$', urlh.headers.get('Content-Range') or '', 'size', default=None)
            return {
                'format_id': 'played',
                'format_note': 'played in browser',
                'url': url,
                'ext': 'mp4',
                'vcodec': _MP4_CODECS.get(video.get('codec'), video.get('codec')),
                'acodec': 'aac' if info['audio'] else 'none',
                'width': video.get('w') or None,
                'height': video.get('h') or None,
                'filesize': int_or_none(size),
                'http_headers': self._PLAYED_HEADERS,
            }
        self.report_warning('None of the links played in the browser matches this video')
        return None
