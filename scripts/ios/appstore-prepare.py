#!/usr/bin/env python3
"""Fill the App Store listing in App Store Connect from apps/ios/AppStore: the text (listing.json), the categories, the
age rating, the review notes and contact, the newest build, and the screenshots (screenshots/iphone/*.jpg,
screenshots/ipad/*.jpg, uploaded in name order, replacing what's there). It doesn't submit for review.

    appstore-prepare.py --key AuthKey.p8 --key-id ID --issuer ISSUER --contact "First|Last|+1 555…|email"

Left to the App Store Connect page (not in the API, or not worth it): App Privacy, price and availability.
"""
import argparse, glob, hashlib, importlib.util, json, os, urllib.request

HERE = os.path.dirname(__file__)
spec = importlib.util.spec_from_file_location("tf", os.path.join(HERE, "testflight-distribute.py"))
tf = importlib.util.module_from_spec(spec)
spec.loader.exec_module(tf)
STORE = os.path.join(HERE, "..", "..", "apps", "ios", "AppStore")
# 6.9" iPhone (1320×2868) and 13" iPad (2064×2752) slots
SLOTS = {"iphone": "APP_IPHONE_67", "ipad": "APP_IPAD_PRO_3GEN_129"}
# The age rating questionnaire: every answer None / No
LEVELS = ["alcoholTobaccoOrDrugUseOrReferences", "contests", "gamblingSimulated", "gunsOrOtherWeapons", "horrorOrFearThemes",
          "matureOrSuggestiveThemes", "medicalOrTreatmentInformation", "profanityOrCrudeHumor", "sexualContentGraphicAndNudity",
          "sexualContentOrNudity", "violenceCartoonOrFantasy", "violenceRealistic", "violenceRealisticProlongedGraphicOrSadistic"]
FLAGS = ["advertising", "ageAssurance", "gambling", "healthOrWellnessTopics", "lootBox", "messagingAndChat", "parentalControls",
         "unrestrictedWebAccess", "userGeneratedContent", "socialMedia", "sharedLocation", "datingAndRelationships"]


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--key", required=True)
    p.add_argument("--key-id", required=True)
    p.add_argument("--issuer", required=True)
    p.add_argument("--contact", required=True, help="First|Last|Phone|Email")
    args = p.parse_args()
    api = tf.Api(args)
    get = lambda path, **q: api.call("GET", path + ("?" + tf.urllib.parse.urlencode(q) if q else ""))
    patch = lambda kind, id, attrs=None, rels=None: api.call("PATCH", f"/{kind}/{id}", {"data": {
        "type": kind, "id": id, **({"attributes": attrs} if attrs else {}), **({"relationships": rels} if rels else {})}})
    listing = json.load(open(os.path.join(STORE, "listing.json")))

    app = get("/apps", **{"filter[bundleId]": tf.BUNDLE_ID})["data"][0]["id"]
    patch("apps", app, {"contentRightsDeclaration": "DOES_NOT_USE_THIRD_PARTY_CONTENT"})

    info = next(i for i in get(f"/apps/{app}/appInfos")["data"] if i["attributes"]["state"] != "READY_FOR_DISTRIBUTION")
    patch("appInfos", info["id"], rels={
        "primaryCategory": {"data": {"type": "appCategories", "id": listing["primaryCategory"]}},
        "secondaryCategory": {"data": {"type": "appCategories", "id": listing["secondaryCategory"]}}})
    for loc in get(f"/appInfos/{info['id']}/appInfoLocalizations")["data"]:
        patch("appInfoLocalizations", loc["id"], {"subtitle": listing["subtitle"], "privacyPolicyUrl": listing["privacyPolicyUrl"]})
    age = get(f"/appInfos/{info['id']}/ageRatingDeclaration")["data"]["id"]
    patch("ageRatingDeclarations", age, {**{k: "NONE" for k in LEVELS}, **{k: False for k in FLAGS}})
    print("app info, categories and age rating set")

    # The version takes the build's own marketing version, so the two match
    build = get("/builds", **{"filter[app]": app, "filter[processingState]": "VALID", "sort": "-uploadedDate", "limit": 1,
                              "include": "preReleaseVersion"})
    build_id = build["data"][0]["id"]
    marketing = build["included"][0]["attributes"]["version"]
    version = next(v for v in get(f"/apps/{app}/appStoreVersions", **{"filter[platform]": "IOS"})["data"]
                   if v["attributes"]["appStoreState"] in ("PREPARE_FOR_SUBMISSION", "DEVELOPER_REJECTED", "REJECTED"))
    vid = version["id"]
    patch("appStoreVersions", vid, {"versionString": marketing, "copyright": listing["copyright"], "releaseType": "AFTER_APPROVAL"},
          {"build": {"data": {"type": "builds", "id": build_id}}})
    print(f"version {marketing} with build {build['data'][0]['attributes']['version']}")

    first, last, phone, email = args.contact.split("|")
    review = {"contactFirstName": first, "contactLastName": last, "contactPhone": phone, "contactEmail": email,
              "demoAccountRequired": False, "notes": listing["reviewNotes"]}
    existing = get(f"/appStoreVersions/{vid}/appStoreReviewDetail").get("data")
    if existing:
        patch("appStoreReviewDetails", existing["id"], review)
    else:
        api.call("POST", "/appStoreReviewDetails", {"data": {"type": "appStoreReviewDetails", "attributes": review,
                 "relationships": {"appStoreVersion": {"data": {"type": "appStoreVersions", "id": vid}}}}})
    print("review details set")

    for loc in get(f"/appStoreVersions/{vid}/appStoreVersionLocalizations")["data"]:
        patch("appStoreVersionLocalizations", loc["id"], {k: listing[k] for k in
              ("description", "keywords", "promotionalText", "supportUrl", "marketingUrl")})
        sets = {s["attributes"]["screenshotDisplayType"]: s["id"] for s in
                get(f"/appStoreVersionLocalizations/{loc['id']}/appScreenshotSets")["data"]}
        for folder, slot in SLOTS.items():
            files = sorted(glob.glob(os.path.join(STORE, "screenshots", folder, "*.jpg")))
            if not files:
                continue
            if slot in sets:
                for shot in get(f"/appScreenshotSets/{sets[slot]}/appScreenshots")["data"]:
                    api.call("DELETE", f"/appScreenshots/{shot['id']}")
            else:
                sets[slot] = api.call("POST", "/appScreenshotSets", {"data": {"type": "appScreenshotSets",
                    "attributes": {"screenshotDisplayType": slot},
                    "relationships": {"appStoreVersionLocalization": {"data": {"type": "appStoreVersionLocalizations", "id": loc["id"]}}}}})["data"]["id"]
            for path in files:
                upload(api, sets[slot], path)
            print(f"{loc['attributes']['locale']} {slot}: {len(files)} screenshots")
    print("done; still by hand: App Privacy, price and availability, then Add for Review")


def upload(api, set_id, path):
    data = open(path, "rb").read()
    shot = api.call("POST", "/appScreenshots", {"data": {"type": "appScreenshots",
        "attributes": {"fileName": os.path.basename(path), "fileSize": len(data)},
        "relationships": {"appScreenshotSet": {"data": {"type": "appScreenshotSets", "id": set_id}}}}})["data"]
    for op in shot["attributes"]["uploadOperations"]:
        req = urllib.request.Request(op["url"], method=op["method"], data=data[op["offset"]:op["offset"] + op["length"]])
        for h in op["requestHeaders"]:
            req.add_header(h["name"], h["value"])
        urllib.request.urlopen(req).read()
    api.call("PATCH", f"/appScreenshots/{shot['id']}", {"data": {"type": "appScreenshots", "id": shot["id"],
             "attributes": {"uploaded": True, "sourceFileChecksum": hashlib.md5(data).hexdigest()}}})


if __name__ == "__main__":
    main()
