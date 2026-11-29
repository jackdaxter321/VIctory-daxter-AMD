# XSEmu Precache Compatibility Guide (`VIctory-daxter-AMD`)

XSEmu currently shows **"Pre-caching shaders unsupported"** for all custom GitHub runners because XSEmu only enables its **Precache** button for built-in curated runners.

`VIctory-daxter-AMD` compiles everything into a **single `victory.exe` binary** and uses the exact same CLI flags, config file, and cache layout as XSEmu's built-in **`VIctory 7900 XTX`** runner (`Shaders + warm --used`). You can drop `VIctory-daxter-AMD`'s `victory.exe` into that runner slot to get full native XSEmu **Precache** support.

---

## Method 1 (Recommended): Use XSEmu's built-in Precache button (`VIctory 7900 XTX` slot)

> **Important:** Use **`VIctory 7900 XTX`** (AMD / wave64), **not** `VIctory-NVIDIA` (which forces `VICTORY_HOST_WAVE=32` for NVIDIA GPUs).

1. **Build `VIctory-daxter-AMD`'s `victory.exe`** (pick either way):
   - **Inside XSEmu:** Add `https://github.com/jackdaxter321/VIctory-daxter-AMD` under **Runners → Add custom runner**, click **Build and install**, then click **Open executable folder** to locate `victory.exe`.
   - **Or locally from PowerShell:**
     ```powershell
     git clone https://github.com/jackdaxter321/VIctory-daxter-AMD
     cd VIctory-daxter-AMD
     cargo build --locked --release -p victory --bin victory
     # Output: target\release\victory.exe
     ```
2. **Install the built-in `VIctory 7900 XTX` runner in XSEmu:**
   - Open **Runners** in XSEmu, select **`VIctory 7900 XTX`**, and click **Install**.
3. **Swap in your `VIctory-daxter-AMD` `victory.exe`:**
   - Click **Open executable folder** on the **`VIctory 7900 XTX`** runner card (`...\runners\victory-7900xtx\bin\`).
   - Copy your `VIctory-daxter-AMD` **`victory.exe`** into that folder, replacing the existing `victory.exe`. *(No other files from this repo are needed — everything is inside `victory.exe`.)*
4. **Run Precache in XSEmu:**
   - Select **`VIctory 7900 XTX`** as your runner and click **Precache**.
   - **Step 1 (`Translating shaders`):** runs `victory.exe shaders --jobs N <gameDir>` (~4–6 minutes once; translates all ~25,790 shaders so character heads and world meshes don't miss PSO deadlines on first launch).
   - **Step 2 (`Building pipelines`):** runs `victory.exe warm --used --jobs N` after you have played once (eliminates shader/PSO traversal stutters).
5. **Play & configure in-game with `F1`:**
   - Launch the game from XSEmu using **`VIctory 7900 XTX`**.
   - Press **`F1`** in-game to change **Preset** (`min` 1080p / `med` 1440p / `max` 4K), **FSR 3 Frame Gen (2x)**, **FSR 4K**, **FPS Cap**, **Ray Tracing**, **FPS Overlay**, etc., then pick **`[ SAVE AND RESTART ]`**. Settings persist in `...\runners\victory-7900xtx\data\settings.txt`.

### Updating later
- **Do not click "Update" on the `VIctory 7900 XTX` card** in XSEmu (that rebuilds stock `VIctory-7900XTX` and overwrites your swapped `victory.exe`).
- Instead, rebuild your custom `VIctory-daxter-AMD` runner (or `git pull` + `cargo build --locked --release -p victory --bin victory`) and copy the new `victory.exe` into `victory-7900xtx\bin\victory.exe`. Your `cache\` and `data\settings.txt` stay intact.

### Optional: AMD FSR 3 Frame Generation (2x) / FSR 4K in XSEmu
- Download AMD's signed FidelityFX SDK 2.x DLLs from [AMD FidelityFX SDK `Kits/FidelityFX/signedbin`](https://github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/tree/v2.4.0/Kits/FidelityFX/signedbin):
  - `amd_fidelityfx_loader_dx12.dll` + `amd_fidelityfx_framegeneration_dx12.dll` (for **FSR 3 Frame Gen**)
  - `amd_fidelityfx_upscaler_dx12.dll` (optional, for **FSR 4K**)
- Place them in `...\runners\victory-7900xtx\data\fidelityfx\` (or `{customRunnerDir}\data\fidelityfx\`), then enable in the **`F1`** menu and select **`[ SAVE AND RESTART ]`**.

---

## Method 2: Keep using the Custom Runner card (manual one-time shader pre-cache)

If you prefer to stay on the custom runner card instead of swapping into `VIctory 7900 XTX`:

- **Option A — Copy an existing standalone cache (10 seconds):**
  1. Click **Open executable folder** on your custom runner (`...\bin\`), go up one folder, and open **`cache\`**.
  2. Copy **`shaders\`** and **`pipelines\`** from `%LOCALAPPDATA%\victory\cache\` (or your standalone `victory.toml` `cache_dir`) into XSEmu's **`cache\`** folder.
- **Option B — Pre-translate shaders once in PowerShell (~4–6 minutes):**
  1. Click **Open executable folder** on your custom runner (`...\bin\`), open PowerShell there, and run:
     ```powershell
     $env:VICTORY_CACHE_DIR = "..\cache"
     $env:VICTORY_DATA_DIR = "..\data"
     .\victory.exe shaders "<path to your game folder>"
     ```
  2. Subsequent launches automatically run `victory warm --used` before starting the game.
