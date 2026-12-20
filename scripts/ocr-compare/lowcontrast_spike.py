#!/usr/bin/env python3
"""#328 RapidOCR low-contrast preflight: small model + gray min-max normalize.

Run from repo root with .venv-ocr/bin/python; writes results to /tmp/opencode.
"""
import json, resource, sys, time, cv2, statistics
sys.path.insert(0, 'scripts/ocr-compare')
import compare
from rapidocr import RapidOCR

samples = compare.load_synthetic()
eng = RapidOCR()

def prep(path):
    img = cv2.imread(path)
    g = cv2.cvtColor(img, cv2.COLOR_BGR2GRAY)
    return cv2.normalize(g, None, 0, 255, cv2.NORM_MINMAX)

def one(sample):
    pre = prep(sample['image'])
    t0 = time.perf_counter()
    res = eng(pre)
    dt = (time.perf_counter() - t0) * 1000.0
    txts = list(res.txts) if res.txts is not None else []
    boxes, scores = res.boxes, res.scores
    words = []
    for i, txt in enumerate(txts):
        box = boxes[i] if boxes is not None and i < len(boxes) else None
        left = top = width = height = 0
        if box is not None and len(box) >= 4:
            xs = [float(p[0]) for p in box]
            ys = [float(p[1]) for p in box]
            left, top = int(min(xs)), int(min(ys))
            width, height = int(max(xs) - left), int(max(ys) - top)
        words.append({'block': 0, 'par': 0, 'line': i, 'word': i,
            'left': left, 'top': top, 'width': width, 'height': height,
            'conf': float(scores[i]) if scores is not None else -1.0,
            'text': str(txt)})
    return {'ok': True, 'words': words, 'lines': txts,
        'text': ' '.join(txts), 'latency_ms': dt}

rows, lat = [], []
for r_i in range(3):
    for s in samples:
        r = one(s)
        if r_i == 0:
            sc = compare.score_sample(s, r)
            sc.update({'id': s['id'], 'cls': s['cls'],
                'raw': {'text': r['text'], 'lines': r['lines'], 'words': r['words']}})
            rows.append(sc)
        if s['cls'] in ('zh_screenshot', 'table', 'lowcontrast'):
            lat.append(r['latency_ms'])
peak_kib = resource.getrusage(resource.RUSAGE_SELF).ru_maxrss
lat_sorted = sorted(lat)
out = {
    'rows': rows,
    'lat_1080': lat,
    'lat_1080_p50_ms': statistics.median(lat_sorted),
    'a4_scan_ms': [r['latency_ms'] for r in rows if r['cls'] == 'a4_scan'],
    'peak_rss_mib': peak_kib / 1024.0,
}
json.dump(out, open('/tmp/opencode/gray_norm_results.json', 'w'), ensure_ascii=False, indent=1)
print('wrote', len(rows), 'rows', len(lat), 'lat', 'P50', round(out['lat_1080_p50_ms'], 1), 'peak MiB', round(out['peak_rss_mib'], 1))
