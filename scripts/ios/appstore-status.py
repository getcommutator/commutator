#!/usr/bin/env python3
"""What App Store Connect holds for the App Store listing, and what's missing before a version can go to App Review.
Read-only.

    appstore-status.py --key AuthKey.p8 --key-id ID --issuer ISSUER

Not in the API, so not checked: the App Privacy answers (Data Collection) and the content rights declaration.
"""
import argparse, importlib.util, json, os

spec = importlib.util.spec_from_file_location("tf", os.path.join(os.path.dirname(__file__), "testflight-distribute.py"))
tf = importlib.util.module_from_spec(spec)
spec.loader.exec_module(tf)

missing = []


def need(ok, what):
    if not ok:
        missing.append(what)


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--key", required=True)
    p.add_argument("--key-id", required=True)
    p.add_argument("--issuer", required=True)
    api = tf.Api(p.parse_args())
    get = lambda path, **q: api.call("GET", path + ("?" + tf.urllib.parse.urlencode(q) if q else ""), ok=(403, 404)) or {}
    show = lambda title, obj: print(f"\n## {title}\n" + json.dumps(obj, indent=2, ensure_ascii=False))

    app = get("/apps", **{"filter[bundleId]": tf.BUNDLE_ID})["data"][0]
    show("app", {"id": app["id"], **{k: app["attributes"].get(k) for k in ("name", "sku", "primaryLocale", "contentRightsDeclaration")}})
    need(app["attributes"].get("contentRightsDeclaration"), "content rights declaration")

    for info in get(f"/apps/{app['id']}/appInfos")["data"]:
        show("appInfo", info["attributes"])
        cat = get(f"/appInfos/{info['id']}/primaryCategory").get("data")
        show("primary category", cat and cat["id"])
        need(cat, "primary category")
        for loc in get(f"/appInfos/{info['id']}/appInfoLocalizations")["data"]:
            show(f"appInfo {loc['attributes']['locale']}", loc["attributes"])
            need(loc["attributes"].get("privacyPolicyUrl"), f"privacy policy URL ({loc['attributes']['locale']})")
        age = get(f"/appInfos/{info['id']}/ageRatingDeclaration").get("data")
        show("age rating", age and age["attributes"])
        need(age and all(v is not None for k, v in age["attributes"].items() if k not in ("ageRatingOverride", "koreaAgeRatingOverride", "ageRatingOverrideV2", "koreaAgeRatingOverrideV2", "developerAgeRatingInfoUrl", "kidsAgeBand", "socialMediaAgeRestricted", "gracRatingClassificationNumber")), "age rating questionnaire")

    show("price schedule", (get(f"/apps/{app['id']}/appPriceSchedule").get("data") or {}).get("id"))
    show("availability", (get(f"/apps/{app['id']}/appAvailabilityV2").get("data") or {}).get("attributes"))

    versions = get(f"/apps/{app['id']}/appStoreVersions", **{"filter[platform]": "IOS"})["data"]
    show("App Store versions", [(v["attributes"]["versionString"], v["attributes"].get("appVersionState") or v["attributes"].get("appStoreState")) for v in versions])
    need(versions, "an App Store version (iOS)")
    for v in versions[:1]:
        vid = v["id"]
        show(f"version {v['attributes']['versionString']}", v["attributes"])
        need(v["attributes"].get("copyright"), "copyright")
        build = get(f"/appStoreVersions/{vid}/build").get("data")
        show("build attached", build and {k: build["attributes"].get(k) for k in ("version", "processingState", "usesNonExemptEncryption")})
        need(build, "a build attached to the version")
        review = get(f"/appStoreVersions/{vid}/appStoreReviewDetail").get("data")
        show("review details", review and review["attributes"])
        need(review and review["attributes"].get("contactEmail"), "App Review contact")
        for loc in get(f"/appStoreVersions/{vid}/appStoreVersionLocalizations")["data"]:
            a = loc["attributes"]
            show(f"listing {a['locale']}", a)
            for field in ("description", "keywords", "supportUrl"):
                need(a.get(field), f"{field} ({a['locale']})")
            sets = get(f"/appStoreVersionLocalizations/{loc['id']}/appScreenshotSets")["data"]
            counts = {s["attributes"]["screenshotDisplayType"]: len(get(f"/appScreenshotSets/{s['id']}/appScreenshots")["data"]) for s in sets}
            show(f"screenshots {a['locale']}", counts)
            need(any(t.startswith("APP_IPHONE_6") and n for t, n in counts.items()), f"iPhone 6.5\"/6.9\" screenshots ({a['locale']})")

    builds = get("/builds", **{"filter[app]": app["id"], "sort": "-uploadedDate", "limit": 3})["data"]
    show("newest builds", [{k: b["attributes"].get(k) for k in ("version", "processingState", "uploadedDate", "usesNonExemptEncryption")} for b in builds])

    print("\n## missing\n" + ("\n".join(f"- {m}" for m in missing) or "nothing the API can see"))


if __name__ == "__main__":
    main()
