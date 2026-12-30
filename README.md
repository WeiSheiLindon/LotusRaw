# LotusRaw

**A RAW photo editor for Android phones, with AI denoise and subject masking that always run locally.**

LotusRaw is based on [RapidRAW](https://github.com/CyberTimon/RapidRAW) by Timon Käch, reworked for phone screens. LotusRaw will always be free and open source.

## AI Use Disclaimer

The code modifications made to this program are fully AI generated. The main page is human-reviewed. The ideas for what features to add and how they should function are mostly human with the exception of some utilities.

**[Download the latest APK](https://github.com/WeiSheiLindon/LotusRaw/releases/latest)**

![LotusRaw editing a photo in landscape with the curves open](docs/images/landscape.jpg)

| Adjustments | Lens correction | Export |
| ----------- | --------------- | ------ |
| ![Adjustments panel](docs/images/adjustments.jpg) | ![Lens correction panel](docs/images/lens-correction.jpg) | ![Export panel](docs/images/export.jpg) |

## What makes it special?

* **AI denoise for RAW photos.** Uses Darktable's RawNIND model on the phone's NPU, or on its GPU if the NPU can't be used. NPU is \~4x faster than the GPU for flagship phones.
* **Made for small screens.** Optimized for both vertical and horizontal. Swipe to the next photo, or hide the system bars for more room.
* **Edits photos where they are.** This is similar to Lightroom Classic or DxO Photolab's folder browser feature, you don't need to add photos to the library to edit them, and they can be viewed as a collection by the folders you created.
* **Fast folder browser.** Search your folders by name and see how many photos each one has. You choose which folders are indexed, so it only looks where your photos are.
* **Full set of adjustments.** Exposure, curves, color grading, film looks, LUTs, crop and automatic lens correction - all of these are from RapidRAW, which this project is built on.
* **Masks and retouching.** Select a subject, sky or face with AI, brush by hand, or remove objects.
* **Export history.** See what you exported and when, and export it again with one tap.

RAW files from most camera makers work, including Sony, Canon, Nikon, Fujifilm, Panasonic and Olympus. See the [full camera list](https://github.com/dnglab/dnglab/blob/main/SUPPORTED_CAMERAS.md).

## Will this run on my phone?

You need a device with Android 11 or newer and at least 8 GB of RAM. These are the phones we have tested LotusRaw on:

| Phone | Chip | AI denoise runs on |
| ----- | ---- | ------------------ |
| Sony Xperia 1 VII | Snapdragon 8 Elite | NPU |
| Fairphone 6 (v1.9) | Snapdragon 7s Gen 3 | GPU |
| LG V60 | Snapdragon 865 | GPU |

NPU support is also included for the Snapdragon 8 Gen 1, 8+ Gen 1, 8 Gen 2, 8 Gen 3, 8 Gen 5 and 8 Elite Gen 5, but due to the small scope of this project at launch, those devices haven't been tested yet. If you have a device which uses one of those chips, or are experiencing issues with any other phone, please [fill out a report](https://github.com/WeiSheiLindon/LotusRaw/issues/new?template=bug_template.yml). If it's about denoise, choose that as the topic.

## Install

1. Download the APK from the [latest release](https://github.com/WeiSheiLindon/LotusRaw/releases/latest).
2. Open it on your phone and install it. Your phone may ask you to allow installs from your browser or file manager if this is your first time sideloading. LotusRaw isn't registered with Google's developer verification, so your phone may make you use Android's advanced installation steps after January 2027. This is intentional, see why [here](https://keepandroidopen.org/).
3. Open a folder. Android will ask for "All files access", which LotusRaw needs to edit photos in their own folders.

## Important information

* **Deleting is permanent.** Deleting a photo in LotusRaw deletes the original file. There is no trash like you may be used to.
* **AI features must download their models before the first use.** After that they work offline, and never need to connect to a server.
* **NPU denoise uses Qualcomm's libraries.** These cannot be distributed as part of the APK due to Qualcomm's licensing terms, so you will be prompted to download these libraries on Snapdragon platforms that support NPU acceleration. If you don't agree to their terms, you can still use AI denoise on the GPU, which will be \~4x slower than the NPU on devices which support both.

## What's different from RapidRAW?

LotusRaw is based on RapidRAW 1.7.5, including its changes up to December 28, 2026. These are the major changes made in LotusRaw since development began.

### AI denoise

* Denoise runs on the phone's NPU or GPU. It never falls back to the processor, because it is not practical to use 100% of a phone's CPU for 10 minutes+
* The RawNIND model works on the untouched RAW data. It replaces RapidRAW's standard AI denoise model.
* The first NPU result on each phone is checked for errors before it is used.
* Denoise can be part of the default preset, so denoising begins as soon as a photo is opened in the editing page, or when it is exported from the library page.
* An icon shows which hardware denoise is running on, and a warning appears if it fails. Exports wait for denoise to finish.

### Made for slab phone screens

* New phone layout, vertical and horizontal, that gives the photo as much room as possible on a small cell phone screen.
* Swipe between photos in the editing page, similar to any gallery app.
* Options to hide the system bars and to replace the panel tabs with a menu.
* Scrolling no longer moves sliders by accident, and scroll bars are easier to grab.
* Hold a control to reset just that one using the reset button in the context menu.
* Smoother typing: the photo stays still when the keyboard opens.

### Files and export

* Open any folder on the phone and edit its photos in place.
* New folder browser that replaces Android's folder picker. It remembers your folders and only reads the ones that changed.
* Export history, and a colour coded "Export Again" button for photos you have already exported.
* The export folder is shown in the export panel and remembered. Exports show up in gallery apps.

### Fixes

* Match Camera no longer gives some vertical photos a washed-out teal look.
* Automatic lens detection recognizes more lenses.
* Graphics settings that were lost after a restart, which broke exports and thumbnails. Android now always uses OpenGL because Vulkan was found to be non-functional on both the Fairphone 6, and Xperia 1 VII we tested it on.
* Photos and panels getting stuck while being dragged. Dragging them is turned off on Android.
* Web links that didn't open on Android.
* Exports and editing now work on the Snapdragon 865, where long graphics work used to crash the app.
* Black and white photos and the color mixer inside masks now show the right colors on Snapdragon phones.

### Left out

* The video editor
* The RapidRAW cloud service. Object removal still works on the phone, and you can still connect your own AI server if you wish.
* Windows, macOS and Linux versions - this is made specifically for Android phones.

## About this project

LotusRaw is an unofficial fork. It is not affiliated with or supported by RapidRAW, so if you have any issues with it, please do not contact the developers of RapidRAW. Because this project was largely developed with the use of AI, I decided to make this a fork, as I can think of many reasons why the original developer would not want to merge AI generated code.

## Credits

* [RapidRAW](https://github.com/CyberTimon/RapidRAW) by Timon Käch, the editor this is built on. If you like LotusRaw, consider supporting the [upstream developer](https://ko-fi.com/cybertimon).
* [RawNIND](https://github.com/trougnouf/rawnind_jddc) by Benoit Brummer and Christophe De Vleeschouwer, the denoise model (GPL-3.0)
* [darktable](https://github.com/darktable-org/darktable), for the converted denoise model and as a reference
* [rawler](https://github.com/dnglab/dnglab), which reads the RAW files
* [Lensfun](https://lensfun.github.io/), source of lens correction data
* [MNN](https://github.com/alibaba/MNN) and [ONNX Runtime](https://github.com/microsoft/onnxruntime), which run the AI models

The full list of credits is in the app's settings.

## License

[AGPL-3.0](LICENSE), the same as RapidRAW. You may use, change and share LotusRaw, as long as you share your source code under the same license.
