// AI usage display for CYD (ESP32-2432S028R).
// One card per provider (5-hour ring, weekly bar, time to reset); tap a card for its
// detail, tap anywhere (or wait 60 s) to leave it.
// Data from the collector two ways, whichever is newer: pushed over USB serial when
// plugged into the Mac ("@U {...}" lines, also carries the time), or fetched over WiFi
// from the LAN (found by mDNS, _ai-usage._tcp; time via NTP).
// WiFi is set up from a phone (captive portal, credentials kept in NVS). Hold the
// screen for 3 s at any time to open WiFi setup again.
#include <Arduino.h>
#include <ArduinoJson.h>
#include <ESPmDNS.h>
#include <HTTPClient.h>
#include <Preferences.h>
#include <TFT_eSPI.h>
#include <WiFi.h>
#include <WiFiManager.h>
#include <XPT2046_Touchscreen.h>
#include <qrcode.h>
#include <time.h>

#include "fonts/NotoSans11.h"
#include "fonts/NotoSans14.h"
#include "fonts/NotoSansBold24.h"
#include "fonts/NotoSansBold18.h"
#include "fonts/NotoSansSemi14.h"

// Optional overrides (git-ignored). Without it the collector is found via mDNS.
#if __has_include("secrets.h")
#include "secrets.h"
#endif

static const char *TZ_INFO = "ICT-7";            // Asia/Bangkok, no DST
static const uint32_t FETCH_MS = 15 * 1000;      // poll collector (one small LAN request)
static const uint32_t STALE_S = 30 * 60;         // provider data older than this is greyed out
static const int MAX_PROVIDERS = 4;

TFT_eSPI tft;

struct Window {
  int used = -1;          // -1 = unknown
  long resetsAt = 0;      // epoch, 0 = unknown
};
struct Provider {
  char name[12] = "";
  bool ok = false;
  bool absent = false;  // not installed / never used: normal, not a failure
  long updatedAt = 0;
  Window fiveHour, weekly;
};

Provider providers[MAX_PROVIDERS];
int providerCount = 0;
long generatedAt = 0;
bool collectorOnline = false;
uint32_t lastUsbMs = 0;           // last data line received over USB
bool everUsb = false;
static const uint32_t USB_FRESH_MS = 20 * 1000;  // collector pushes every 5 s
static bool usbActive() { return everUsb && millis() - lastUsbMs < USB_FRESH_MS; }
bool wifiConfigured = false;      // a network is saved
bool haveData = false;

uint32_t lastFetch = 0;
int lastDrawnMinute = -1;

// ------------------------------------------------------------------ colours
// Design A palette (canvas "AI usage display — UI concepts").
static uint16_t rgb(uint32_t hex) { return tft.color565(hex >> 16, (hex >> 8) & 0xFF, hex & 0xFF); }
static uint16_t C_BG, C_CARD, C_TRACK, C_TEXT, C_DIM, C_STALE, C_WARN, C_AMBER, C_RED, C_OK;
// Corner text (date, clock, footer) is kept low-key so the cards stand out.
static uint16_t C_CORNER, C_WIFI_OK, C_WIFI_WARN, C_WIFI_DOWN;

static void initColours() {
  C_BG = rgb(0x0B0D10); C_CARD = rgb(0x15181D); C_TRACK = rgb(0x262A31);
  C_TEXT = rgb(0xE8EAED); C_DIM = rgb(0x9AA0A8); C_STALE = rgb(0x5A606A);
  C_WARN = rgb(0xE0A458); C_AMBER = rgb(0xF2B84B); C_RED = rgb(0xFF6B6B); C_OK = rgb(0x3DDC84);
  // All four corners: one colour (5.1:1 on C_BG), Noto Sans 14.
  C_CORNER = rgb(0x7D838C);
  C_WIFI_OK = rgb(0x4CAF7A); C_WIFI_WARN = rgb(0xC99A3E); C_WIFI_DOWN = rgb(0xE05A5A);
}

enum Brand { B_CLAUDE, B_CODEX, B_GEMINI, B_OTHER };
static Brand brandOf(const Provider &p) {
  if (!strcmp(p.name, "CLAUDE")) return B_CLAUDE;
  if (!strcmp(p.name, "CODEX")) return B_CODEX;
  if (!strcmp(p.name, "GEMINI")) return B_GEMINI;
  return B_OTHER;
}
static uint16_t brandColour(Brand b) {
  switch (b) {
    case B_CLAUDE: return rgb(0xD97757);
    case B_CODEX: return rgb(0x3FC1A5);
    case B_GEMINI: return rgb(0x6E9BFF);
    default: return C_TEXT;
  }
}
// Usage colour: brand colour, amber from 70%, red from 90%, grey when stale.
static uint16_t usageColour(int used, Brand b, bool stale) {
  if (stale) return C_STALE;
  if (used >= 90) return C_RED;
  if (used >= 70) return C_AMBER;
  return brandColour(b);
}

// -------------------------------------------------------------------- time
static bool timeValid() { return time(nullptr) > 1700000000; }

// Effective window: a passed reset means the quota is fresh.
static Window effective(const Window &w) {
  Window e = w;
  if (e.resetsAt > 0 && timeValid() && e.resetsAt <= (long)time(nullptr)) { e.used = 0; e.resetsAt = 0; }
  return e;
}

static void fmtLeft(long epoch, char *out, size_t n) {
  if (epoch <= 0 || !timeValid()) { snprintf(out, n, "--"); return; }
  long left = epoch - (long)time(nullptr);
  if (left <= 0) { snprintf(out, n, "now"); return; }
  long d = left / 86400, h = (left % 86400) / 3600, m = (left % 3600) / 60;
  if (d > 0) snprintf(out, n, "%ldd %ldh", d, h);
  else if (h > 0) snprintf(out, n, "%ldh %02ldm", h, m);
  else snprintf(out, n, "%ldm", m);
}

static void fmtAt(long epoch, char *out, size_t n) {
  if (epoch <= 0) { snprintf(out, n, " "); return; }
  time_t t = epoch, now = time(nullptr);
  struct tm tm, tn;
  localtime_r(&t, &tm);
  localtime_r(&now, &tn);
  if (tm.tm_yday == tn.tm_yday && tm.tm_year == tn.tm_year) strftime(out, n, "at %H:%M today", &tm);
  else strftime(out, n, "at %H:%M %a", &tm);
}

static bool isStale(const Provider &p) {
  return timeValid() && p.updatedAt > 0 && (long)time(nullptr) - p.updatedAt > (long)STALE_S;
}

// ------------------------------------------------------------------ drawing
// Every region (header, each card, footer) is drawn off-screen in a sprite and pushed
// in one go, so updates never flash black. Drawing code uses region-local coordinates.
enum Screen { OVERVIEW, DETAIL };
Screen screen = OVERVIEW;
static bool onDetail() { return screen == DETAIL; }
int detailIdx = 0;
uint32_t lastTouchMs = 0;

// Refresh button. The board cannot read the CLIs itself, so the button only *asks* the
// Mac; `refreshAskedMs` keeps the footer saying so until data newer than `refreshBaseAt`
// arrives or the wait times out. The button is the "updated HH:MM" corner itself: that
// time is exactly what a refresh changes, so the tap and its result are in one place.
static const int FOOTER_Y = 216;    // top of the footer strip
static const int REFRESH_X = 190;   // taps right of this, in that strip, ask for one
static const uint32_t REFRESH_WAIT_MS = 12 * 1000;
static uint32_t refreshAskedMs = 0;
static long refreshBaseAt = 0;
static bool refreshBusy() { return refreshAskedMs && millis() - refreshAskedMs < REFRESH_WAIT_MS; }
static long newestUpdatedAt() {
  long newest = 0;
  for (int i = 0; i < providerCount; i++) newest = max(newest, providers[i].updatedAt);
  return newest;
}

TFT_eSprite spr(&tft);
TFT_eSPI *g = &tft;  // current drawing target

template <typename F>
static void region(int x, int y, int w, int h, F draw) {
  if (spr.createSprite(w, h)) {
    g = &spr;
    spr.fillSprite(C_BG);
    draw();
    spr.pushSprite(x, y);
    spr.deleteSprite();
  } else {  // out of RAM: draw straight to the screen (may flicker)
    g = &tft;
    tft.setViewport(x, y, w, h);
    tft.fillRect(0, 0, w, h, C_BG);
    draw();
    tft.resetViewport();
  }
  g = &tft;
}

// Smooth (anti-aliased) Noto Sans fonts from flash. Each TFT_eSPI object keeps its own
// loaded font, so track what is loaded on the screen and on the sprite.
static const uint8_t *loadedFont[2] = {nullptr, nullptr};
static void useFont(const uint8_t *f) {
  int i = g == &spr ? 1 : 0;
  if (loadedFont[i] == f) return;
  if (loadedFont[i]) g->unloadFont();
  g->loadFont(f);
  loadedFont[i] = f;
}

// Number in a big font followed by a small "%", centred on cx, sitting on baseline y.
static void drawPercent(int used, int cx, int y, const uint8_t *big, uint16_t fg, uint16_t bg) {
  char num[8];
  if (used < 0) snprintf(num, sizeof num, "--");
  else snprintf(num, sizeof num, "%d", used);
  useFont(big);
  int wn = g->textWidth(num);
  useFont(NotoSans14);
  int wp = used < 0 ? 0 : g->textWidth("%");
  int x = cx - (wn + wp) / 2;
  g->setTextColor(fg, bg);
  g->setTextDatum(L_BASELINE);
  useFont(big);
  g->drawString(num, x, y);
  if (used >= 0) {
    useFont(NotoSans14);
    g->drawString("%", x + wn + 1, y);
  }
}

// WiFi fan icon, bottom point at (cx, by). Colour = connection state.
static void drawWifi(int cx, int by, uint16_t c, uint16_t bg) {
  g->fillCircle(cx, by - 1, 2, c);
  g->drawSmoothArc(cx, by, 7, 5, 135, 225, c, bg, true);
  g->drawSmoothArc(cx, by, 12, 10, 135, 225, c, bg, true);
}

// USB plug icon, cable end at (cx, by): shown while data comes over USB.
static void drawUsb(int cx, int by, uint16_t c, uint16_t bg) {
  g->fillRoundRect(cx - 6, by - 11, 12, 8, 2, c);  // plug body
  g->fillRect(cx - 4, by - 15, 2, 4, c);           // pins
  g->fillRect(cx + 2, by - 15, 2, 4, c);
  g->fillRect(cx - 1, by - 3, 3, 4, c);            // cable
}



// Simplified marks drawn with primitives (not the official logos).
// -DTEXT_ONLY_LOGOS=1 draws a plain brand-coloured dot instead, for hardware you sell.
static void drawLogo(Brand b, int cx, int cy, uint16_t bg) {
  uint16_t c = brandColour(b);
#ifdef TEXT_ONLY_LOGOS
  (void)bg;
  g->fillCircle(cx, cy, 7, c);
  return;
#else
  switch (b) {
    case B_CLAUDE:  // starburst
      g->drawWideLine(cx, cy - 8, cx, cy + 8, 2.4, c, bg);
      g->drawWideLine(cx - 8, cy, cx + 8, cy, 2.4, c, bg);
      g->drawWideLine(cx - 6, cy - 6, cx + 6, cy + 6, 2.4, c, bg);
      g->drawWideLine(cx + 6, cy - 6, cx - 6, cy + 6, 2.4, c, bg);
      break;
    case B_CODEX:  // terminal prompt
      g->drawRoundRect(cx - 9, cy - 8, 18, 16, 4, c);
      g->drawRoundRect(cx - 8, cy - 7, 16, 14, 3, c);
      g->drawWideLine(cx - 4, cy - 3, cx - 1, cy, 1.8, c, bg);
      g->drawWideLine(cx - 1, cy, cx - 4, cy + 3, 1.8, c, bg);
      g->drawWideLine(cx + 1, cy + 3, cx + 5, cy + 3, 1.8, c, bg);
      break;
    case B_GEMINI:  // four-point sparkle
      g->fillTriangle(cx, cy - 9, cx - 3, cy, cx + 3, cy, c);
      g->fillTriangle(cx, cy + 9, cx - 3, cy, cx + 3, cy, c);
      g->fillTriangle(cx - 9, cy, cx, cy - 3, cx, cy + 3, c);
      g->fillTriangle(cx + 9, cy, cx, cy - 3, cx, cy + 3, c);
      break;
    default:
      g->fillCircle(cx, cy, 6, c);
  }
#endif
}

// Ring gauge from 12 o'clock, clockwise. TFT_eSPI arcs: 0 deg = 6 o'clock, clockwise.
static void drawRing(int cx, int cy, int r, int thick, int used, uint16_t fg, uint16_t bg) {
  g->drawSmoothArc(cx, cy, r, r - thick, 0, 360, C_TRACK, bg, false);
  if (used <= 0) return;
  int deg = constrain(used, 1, 100) * 360 / 100;
  if (deg < 4) deg = 4;
  int end = 180 + deg;
  if (end <= 360) {
    g->drawSmoothArc(cx, cy, r, r - thick, 180, end, fg, bg, true);
  } else {
    g->drawSmoothArc(cx, cy, r, r - thick, 180, 360, fg, bg, false);
    g->drawSmoothArc(cx, cy, r, r - thick, 0, end - 360, fg, bg, end - 360 > 6);
  }
}

// Corners: date (top left), time + WiFi icon (top right), "by MiraLabs" (bottom left),
// update time (bottom right). Same font, size and colour in all four.
static void drawHeader() {
  region(0, 0, 320, 31, [] {
    char date[20] = "syncing time", clock[8] = "--:--";
    if (timeValid()) {
      time_t now = time(nullptr);
      struct tm tm;
      localtime_r(&now, &tm);
      strftime(date, sizeof date, "%a %d %b %Y", &tm);
      strftime(clock, sizeof clock, "%H:%M", &tm);
    }
    if (usbActive()) {
      drawUsb(304, 23, C_WIFI_OK, C_BG);
    } else {
      uint16_t wifi = WiFi.status() != WL_CONNECTED ? C_WIFI_DOWN : collectorOnline ? C_WIFI_OK : C_WIFI_WARN;
      drawWifi(304, 21, wifi, C_BG);
    }
    useFont(NotoSans14);
    g->setTextColor(C_CORNER, C_BG);
    g->setTextDatum(MR_DATUM);
    g->drawString(clock, 288, 16);
    g->setTextDatum(ML_DATUM);
    if (!onDetail()) {
      g->drawString(date, 10, 16);
    } else {
      g->drawWideLine(18, 10, 12, 16, 2, C_CORNER, C_BG);  // back chevron
      g->drawWideLine(12, 16, 18, 22, 2, C_CORNER, C_BG);
      const Provider &p = providers[detailIdx];
      drawLogo(brandOf(p), 38, 16, C_BG);
      g->drawString(p.name, 54, 16);
    }
  });
}

static void drawFooter() {
  region(0, FOOTER_Y, 320, 24, [] {
    useFont(NotoSans14);
    g->setTextColor(C_CORNER, C_BG);
    g->setTextDatum(ML_DATUM);
    g->drawString("by MiraLabs", 10, 12);
    char buf[32] = "updated --";
    long when = screen == DETAIL ? providers[detailIdx].updatedAt : generatedAt;
    if (when > 0) {
      time_t t = when;
      struct tm tm;
      localtime_r(&t, &tm);
      strftime(buf, sizeof buf, screen == DETAIL ? "data from %H:%M" : "updated %H:%M", &tm);
    }
    // This corner is also the refresh button on the overview, so it says when it is
    // waiting on one: the answer lands in this very string.
    bool busy = !onDetail() && refreshBusy();
    if (busy) strcpy(buf, "refreshing...");
    g->setTextColor(busy ? C_OK : C_CORNER, C_BG);
    g->setTextDatum(MR_DATUM);
    g->drawString(buf, 310, 12);
  });
}

static void cardGeom(int i, int &x, int &w) {
  int n = max(providerCount, 1);
  w = (304 - 6 * (n - 1)) / n;
  x = 8 + i * (w + 6);
}
static const int CARD_Y = 34, CARD_H = 180;

// Most people use one or two of the three, so an empty card is normal, not a fault: it stays
// dim. Only a provider that is installed and failing gets the louder word.
static const char *TEXT_ABSENT = "n/a";
static const char *TEXT_ERROR = "ERR";

static void drawCard(int i) {
  int cardX, w;
  cardGeom(i, cardX, w);
  region(cardX, CARD_Y, w, CARD_H, [i, w] {
    const Provider &p = providers[i];
    Brand b = brandOf(p);
    bool stale = isStale(p);
    int cx = w / 2;
    g->fillRoundRect(0, 0, w, CARD_H, 10, C_CARD);

    drawLogo(b, 16, 17, C_CARD);
    useFont(NotoSansSemi14);
    g->setTextColor(stale ? C_DIM : C_TEXT, C_CARD);
    g->setTextDatum(ML_DATUM);
    g->drawString(p.name, 30, 17);

    int ry = 72;
    if (!p.ok) {
      drawRing(cx, ry, 34, 7, 0, C_STALE, C_CARD);
      g->setTextColor(p.absent ? C_DIM : C_AMBER, C_CARD);
      g->setTextDatum(MC_DATUM);
      g->drawString(p.absent ? TEXT_ABSENT : TEXT_ERROR, cx, ry);
      return;
    }
    Window f = effective(p.fiveHour), wk = effective(p.weekly);
    drawRing(cx, ry, 34, 7, f.used, usageColour(f.used, b, stale), C_CARD);
    drawPercent(f.used, cx, ry + 3, NotoSansBold18, C_TEXT, C_CARD);
    useFont(NotoSans11);  // small and dim so the % stays the focus
    g->setTextColor(C_STALE, C_CARD);
    g->setTextDatum(MC_DATUM);
    g->drawString("5h", cx, ry + 15);
    useFont(NotoSans14);

    char buf[20];
    if (stale) {  // data too old to trust: say how old instead of the countdown
      long age = ((long)time(nullptr) - p.updatedAt) / 60;
      if (age >= 60) snprintf(buf, sizeof buf, "data %ldh old", age / 60);
      else snprintf(buf, sizeof buf, "data %ldm old", age);
      g->setTextColor(C_WARN, C_CARD);
    } else {
      char left[16];
      fmtLeft(f.resetsAt, left, sizeof left);
      snprintf(buf, sizeof buf, "in %s", left);
    }
    g->drawString(buf, cx, 124);

    g->setTextColor(C_DIM, C_CARD);
    g->setTextDatum(ML_DATUM);
    g->drawString("week", 8, 150);
    if (wk.used < 0) snprintf(buf, sizeof buf, "--");
    else snprintf(buf, sizeof buf, "%d%%", wk.used);
    useFont(NotoSansSemi14);
    g->setTextColor(C_TEXT, C_CARD);
    g->setTextDatum(MR_DATUM);
    g->drawString(buf, w - 8, 150);
    int bw = w - 16;
    g->fillRoundRect(8, 164, bw, 5, 2, C_TRACK);
    if (wk.used > 0) {
      int fill = max(4, bw * constrain(wk.used, 0, 100) / 100);
      g->fillRoundRect(8, 164, fill, 5, 2, usageColour(wk.used, b, stale));
    }
  });
}

static void drawDetailCard(int col, const char *label, const Window &win, Brand b, bool stale, bool ok,
                           bool absent) {
  const int w = 148;
  region(8 + col * 156, CARD_Y, w, CARD_H, [&] {
    int cx = w / 2;
    g->fillRoundRect(0, 0, w, CARD_H, 10, C_CARD);
    useFont(NotoSansSemi14);
    g->setTextColor(C_DIM, C_CARD);
    g->setTextDatum(MC_DATUM);
    g->drawString(label, cx, 15);
    int ry = 74;
    if (!ok) {
      drawRing(cx, ry, 44, 9, 0, C_STALE, C_CARD);
      g->setTextColor(absent ? C_DIM : C_AMBER, C_CARD);
      g->drawString(absent ? TEXT_ABSENT : TEXT_ERROR, cx, ry);
      return;
    }
    Window e = effective(win);
    drawRing(cx, ry, 44, 9, e.used, usageColour(e.used, b, stale), C_CARD);
    drawPercent(e.used, cx, ry + 8, NotoSansBold24, C_TEXT, C_CARD);
    char buf[24], left[16];
    fmtLeft(e.resetsAt, left, sizeof left);
    snprintf(buf, sizeof buf, "resets in %s", left);
    useFont(NotoSans14);
    g->setTextColor(C_TEXT, C_CARD);
    g->setTextDatum(MC_DATUM);
    g->drawString(buf, cx, 138);
    fmtAt(e.resetsAt, buf, sizeof buf);
    g->setTextColor(C_DIM, C_CARD);
    g->drawString(buf, cx, 158);
  });
}

static void drawBody() {
  if (!haveData) {
    region(0, 31, 320, 185, [] {
      useFont(NotoSans14);
      g->setTextDatum(MC_DATUM);
      g->setTextColor(C_DIM, C_BG);
      g->drawString(collectorOnline ? "no data" : "waiting for collector...", 160, 90);
    });
    return;
  }
  if (screen == DETAIL && detailIdx < providerCount) {
    const Provider &p = providers[detailIdx];
    Brand b = brandOf(p);
    bool stale = isStale(p);
    drawDetailCard(0, "5-HOUR", p.fiveHour, b, stale, p.ok, p.absent);
    drawDetailCard(1, "WEEKLY", p.weekly, b, stale, p.ok, p.absent);
  } else {
    for (int i = 0; i < providerCount; i++) drawCard(i);
  }
}

// Redraw everything in place. Use clearScreen() first only when the layout changes
// (screen switch, provider count change), which is the one deliberate flash.
static void drawAll() {
  drawHeader();
  drawBody();
  drawFooter();
}

// ------------------------------------------------------------------ touch hw
// CYD touch controller: XPT2046 on its own SPI bus.
#define XPT_IRQ 36
#define XPT_MOSI 32
#define XPT_MISO 39
#define XPT_CLK 25
#define XPT_CS 33
SPIClass touchSpi(VSPI);
XPT2046_Touchscreen touch(XPT_CS, XPT_IRQ);

// ------------------------------------------------------------------ network
static const char *SETUP_AP = "MiraLabs-Setup";
static const uint32_t PORTAL_TIMEOUT_S = 5 * 60;

// Full-screen message, used before the dashboard is up.
static bool readUsb();  // defined with the data parsing below

static void message(const char *line1, const char *line2 = nullptr) {
  g = &tft;
  tft.fillScreen(C_BG);
  useFont(NotoSansSemi14);
  tft.setTextDatum(MC_DATUM);
  tft.setTextColor(C_TEXT, C_BG);
  tft.drawString(line1, 160, line2 ? 108 : 120);
  if (line2) {
    useFont(NotoSans14);
    tft.setTextColor(C_DIM, C_BG);
    tft.drawString(line2, 160, 132);
  }
}

// Setup screen: steps on the left, a QR code that joins the setup WiFi on the right.
// Setup-AP password, ~59 bits. Short enough to brute-force from a captured handshake and an
// attacker could decrypt the session the user types their own WiFi password into.
static char apPass[13];
static void drawSetupScreen() {
  g = &tft;
  tft.fillScreen(C_BG);
  tft.setTextDatum(TL_DATUM);
  useFont(NotoSansBold24);
  tft.setTextColor(C_TEXT, C_BG);
  tft.drawString("Set up WiFi", 12, 14);
  useFont(NotoSans14);
  tft.setTextColor(C_DIM, C_BG);
  tft.drawString("1. Scan the code, or join", 12, 56);
  useFont(NotoSansSemi14);
  tft.setTextColor(C_TEXT, C_BG);
  tft.drawString(SETUP_AP, 26, 76);
  useFont(NotoSans14);
  tft.setTextColor(C_DIM, C_BG);
  tft.drawString("password", 26, 98);
  useFont(NotoSansSemi14);
  tft.setTextColor(C_TEXT, C_BG);
  tft.drawString(apPass, 26, 118);
  useFont(NotoSans14);
  tft.setTextColor(C_DIM, C_BG);
  tft.drawString("2. The setup page opens", 12, 144);
  tft.drawString("3. Pick your 2.4 GHz WiFi", 12, 166);
  tft.drawString("    and enter its password", 12, 184);
  tft.setTextColor(C_CORNER, C_BG);
  tft.drawString("No page? open 192.168.4.1", 12, 206);

  char payload[80];
  snprintf(payload, sizeof payload, "WIFI:T:WPA;S:%s;P:%s;;", SETUP_AP, apPass);
  QRCode qr;
  uint8_t buf[qrcode_getBufferSize(4)];
  qrcode_initText(&qr, buf, 4, ECC_LOW, payload);
  const int scale = 3, quiet = 2 * scale;
  int size = qr.size * scale + 2 * quiet;
  int x0 = 312 - size, y0 = (240 - size) / 2;
  tft.fillRoundRect(x0, y0, size, size, 4, TFT_WHITE);
  for (int y = 0; y < qr.size; y++)
    for (int x = 0; x < qr.size; x++)
      if (qrcode_getModule(&qr, x, y))
        tft.fillRect(x0 + quiet + x * scale, y0 + quiet + y * scale, scale, scale, TFT_BLACK);
}

static void configurePortal(WiFiManager &wm) {
  static const char ALPHABET[] = "abcdefghjkmnpqrstuvwxyz23456789";  // no 0/O/1/I/l: it is read off the screen
  const size_t n = sizeof ALPHABET - 1;
  for (size_t i = 0; i < sizeof apPass - 1; i++) {
    // Rejection sampling: 2^32 % 30 != 0, so a plain modulo would favour the first symbols.
    uint32_t limit = UINT32_MAX - (UINT32_MAX % n);
    uint32_t r;
    do { r = esp_random(); } while (r >= limit);
    apPass[i] = ALPHABET[r % n];
  }
  apPass[sizeof apPass - 1] = 0;
  wm.setDebugOutput(false);  // its log prints the SSID
  wm.setTitle("MiraLabs AI usage");
  wm.setClass("invert");  // dark page
  std::vector<const char *> menu = {"wifi", "exit"};
  wm.setMenu(menu);
  wm.setRemoveDuplicateAPs(true);
  wm.setConnectTimeout(20);
  wm.setConnectRetries(3);  // a router slow to answer at boot shouldn't open the setup page
  wm.setConfigPortalTimeout(PORTAL_TIMEOUT_S);
  wm.setAPCallback([](WiFiManager *) { drawSetupScreen(); });
  wm.setSaveConfigCallback([] { message("Saved", "connecting..."); });
}

// First boot / unknown network: run the phone setup portal. Saved network: just connect.
static void setupWiFi() {
  WiFi.mode(WIFI_STA);
  WiFi.setSleep(false);
  WiFi.setAutoReconnect(true);
  WiFiManager wm;
  wifiConfigured = wm.getWiFiIsSaved();
  if (wifiConfigured) {  // saved network: try it, but never block on it (USB may be enough)
    message("connecting WiFi...");
    WiFi.begin();
    uint32_t start = millis();
    while (WiFi.status() != WL_CONNECTED && millis() - start < 20000) {
      readUsb();
      delay(50);
    }
    WiFi.setSleep(false);
    if (WiFi.status() == WL_CONNECTED)
      Serial.printf("WiFi ok %s rssi %d\n", WiFi.localIP().toString().c_str(), WiFi.RSSI());
    else
      Serial.println("WiFi not reachable now; will keep retrying (USB still works)");
    return;
  }
  // No network saved: open the setup portal, but leave it as soon as USB data arrives.
  configurePortal(wm);
  wm.setConfigPortalBlocking(false);
  wm.startConfigPortal(SETUP_AP, apPass);
  uint32_t start = millis();
  while (millis() - start < PORTAL_TIMEOUT_S * 1000UL) {
    wm.process();
    if (WiFi.status() == WL_CONNECTED) { wifiConfigured = true; break; }
    if (readUsb()) { Serial.println("usb data: closing WiFi setup"); break; }
    delay(10);
  }
  if (WiFi.status() != WL_CONNECTED) wm.stopConfigPortal();
  WiFi.mode(WIFI_STA);
  WiFi.setSleep(false);
}

// Long-press: open the setup portal on demand. Timing out keeps the saved network.
static void openWiFiSetup() {
  WiFiManager wm;
  configurePortal(wm);
  bool saved = wm.startConfigPortal(SETUP_AP, apPass);
  if (saved) wifiConfigured = true;
  if (!saved) {
    message("WiFi unchanged", "reconnecting...");
    WiFi.mode(WIFI_STA);
    WiFi.begin();
    uint32_t start = millis();
    while (WiFi.status() != WL_CONNECTED && millis() - start < 15000) delay(250);
  }
  Serial.printf("WiFi setup %s, %s\n", saved ? "saved" : "unchanged",
                WiFi.status() == WL_CONNECTED ? WiFi.localIP().toString().c_str() : "offline");
}

static void handleTouch();  // kept responsive while reconnect waits

// Later drops: reconnect with the saved network (never opens the portal).
// Out of range this always fails, so back off instead of blocking the loop every poll.
static const uint32_t WIFI_RETRY_MS = 60 * 1000;
static uint32_t lastReconnectMs = 0;
static void reconnectWiFi() {
  if (!wifiConfigured || WiFi.status() == WL_CONNECTED) return;
  if (lastReconnectMs && millis() - lastReconnectMs < WIFI_RETRY_MS) return;
  lastReconnectMs = millis();
  WiFi.reconnect();
  uint32_t start = millis();
  while (WiFi.status() != WL_CONNECTED && millis() - start < 8000) {
    readUsb();
    handleTouch();
    delay(30);
  }
  Serial.printf("WiFi reconnect %s (status %d)\n", WiFi.status() == WL_CONNECTED ? "ok" : "failed",
                (int)WiFi.status());
}

// Collector address: COLLECTOR_HOST from secrets.h if set, else mDNS service discovery.
static IPAddress collectorIp;
static IPAddress failedIp;  // last address that stopped answering: never the fallback
static int httpFailStreak = 0;
static uint16_t collectorPort = 0;

static bool findCollector() {
#ifdef COLLECTOR_HOST
  String host = COLLECTOR_HOST;
  if (host.endsWith(".local")) {
    collectorIp = MDNS.queryHost(host.substring(0, host.length() - 6), 2000);
    if (collectorIp == IPAddress(0, 0, 0, 0)) return false;
  } else if (!collectorIp.fromString(host)) {
    return false;
  }
  collectorPort = COLLECTOR_PORT;
  return true;
#else
  // mDNS answers are sometimes missed: try a few times, then use the last address that worked.
  Preferences prefs;
  for (int attempt = 0; attempt < 3; attempt++) {
    int n = MDNS.queryService("ai-usage", "tcp");
    if (n > 0) {
      IPAddress ip = MDNS.IP(0);
      uint16_t port = MDNS.port(0);
      if (ip == IPAddress(0, 0, 0, 0)) {  // answer had no A record: resolve the host name
        String h = MDNS.hostname(0);
        if (h.endsWith(".local")) h = h.substring(0, h.length() - 6);
        if (h.length()) ip = MDNS.queryHost(h, 2000);
      }
      if (ip != IPAddress(0, 0, 0, 0) && port) {
        collectorIp = ip;
        collectorPort = port;
        failedIp = IPAddress();
        prefs.begin("collector", false);
        prefs.putUInt("ip", (uint32_t)ip);
        prefs.putUShort("port", port);
        prefs.end();
        Serial.printf("collector found %s:%u\n", ip.toString().c_str(), port);
        return true;
      }
    }
    delay(500);
  }
  prefs.begin("collector", true);
  uint32_t ip = prefs.getUInt("ip", 0);
  uint16_t port = prefs.getUShort("port", 0);
  prefs.end();
  if (!ip || !port || IPAddress(ip) == failedIp) return false;
  collectorIp = IPAddress(ip);
  collectorPort = port;
  Serial.printf("collector (last known) %s:%u\n", collectorIp.toString().c_str(), port);
  return true;
#endif
}

static void readWindow(JsonVariantConst v, Window &w) {
  w.used = v["used"].isNull() ? -1 : v["used"].as<int>();
  w.resetsAt = v["resets_at"].isNull() ? 0 : v["resets_at"].as<long>();
}

static void applyUsage(JsonVariantConst doc);

static bool fetchUsage() {
  if (WiFi.status() != WL_CONNECTED) return false;
  if (collectorPort == 0 && !findCollector()) { Serial.println("collector not found (mDNS)"); return false; }

  uint32_t t0 = millis();
  HTTPClient http;
  http.setConnectTimeout(3000);
  http.setTimeout(5000);
  if (!http.begin(collectorIp.toString(), collectorPort, "/usage.json")) {
    Serial.println("http.begin failed");
    return false;
  }
  int code = http.GET();
  if (code != 200) {
    Serial.printf("HTTP %d\n", code);
    http.end();
    if (++httpFailStreak >= 2) {  // twice in a row: the Mac may have a new address,
      failedIp = collectorIp;     // so look it up again and don't fall back to this one
      collectorPort = 0;
    }
    return false;
  }
  // Any host on the LAN can answer the mDNS query. getString() reads the body before anything
  // can measure it, so check the length first; -1 means chunked, which the collector never is.
  const int MAX_BODY = 8 * 1024;
  int len = http.getSize();
  if (len < 0 || len > MAX_BODY) {
    Serial.printf("refusing body, length %d\n", len);
    http.end();
    return false;
  }
  String body = http.getString();
  http.end();

  JsonDocument doc;
  DeserializationError err = deserializeJson(doc, body);
  if (err) { Serial.printf("JSON: %s\n", err.c_str()); return false; }
  long gen = doc["generated_at"] | 0L;
  if (usbActive() || gen < generatedAt) return true;  // USB already gave newer data
  applyUsage(doc.as<JsonVariantConst>());
  httpFailStreak = 0;
  Serial.printf("fetch ok %lums rssi %d\n", millis() - t0, WiFi.RSSI());
  return true;
}

static void applyUsage(JsonVariantConst doc) {
  generatedAt = doc["generated_at"] | 0L;
  bool wasBusy = refreshBusy();
  providerCount = 0;
  for (JsonVariantConst p : doc["providers"].as<JsonArrayConst>()) {
    if (providerCount >= MAX_PROVIDERS) break;
    Provider &dst = providers[providerCount++];
    strlcpy(dst.name, p["name"] | "?", sizeof dst.name);
    dst.ok = p["ok"] | false;
    dst.absent = p["absent"] | false;
    dst.updatedAt = p["updated_at"] | 0L;
    readWindow(p["five_hour"], dst.fiveHour);
    readWindow(p["weekly"], dst.weekly);
  }
  haveData = true;
  // The Mac answered with something newer than the moment the button was pressed: the
  // refresh landed, so stop lighting the icon.
  if (wasBusy && newestUpdatedAt() > refreshBaseAt) refreshAskedMs = 0;
}

// USB: the collector writes "@U {"t":epoch,"d":{...usage...}}" lines. Returns true when a
// line was applied. Also sets the clock from "t" when NTP is not available.
static char usbLine[3072];
static size_t usbLen = 0;
static bool readUsb() {
  bool applied = false;
  while (Serial.available()) {
    char ch = (char)Serial.read();
    if (ch == '\r') continue;
    if (ch != '\n') {
      if (usbLen < sizeof usbLine - 1) usbLine[usbLen++] = ch;
      else usbLen = sizeof usbLine;  // too long: drop this line
      continue;
    }
    bool valid = usbLen < sizeof usbLine && usbLen > 3 && !strncmp(usbLine, "@U ", 3);
    usbLine[min(usbLen, sizeof usbLine - 1)] = 0;
    usbLen = 0;
    if (!valid) continue;
    JsonDocument doc;
    if (deserializeJson(doc, usbLine + 3)) continue;
    long t = doc["t"] | 0L;
    if (t > 1700000000 && (!timeValid() || labs((long)time(nullptr) - t) > 5)) {
      struct timeval tv = {t, 0};
      settimeofday(&tv, nullptr);
    }
    applyUsage(doc["d"]);
    if (!everUsb) Serial.println("usb: receiving data");
    everUsb = true;
    lastUsbMs = millis();
    applied = true;
  }
  return applied;
}

// ------------------------------------------------------------------ refresh
// The button asks the Mac to go and look: on USB that is one line up the serial port
// (the collector watches for "@R"), on WiFi the same request as GET /refresh. The Mac
// decides whether to act — it rate limits probes, so a flurry of taps costs nothing.
static bool askRefreshOverHttp() {
  if (WiFi.status() != WL_CONNECTED) return false;
  if (collectorPort == 0 && !findCollector()) return false;
  HTTPClient http;
  http.setConnectTimeout(2000);
  http.setTimeout(3000);
  if (!http.begin(collectorIp.toString(), collectorPort, "/refresh")) return false;
  int code = http.GET();
  http.end();
  Serial.printf("refresh over wifi: HTTP %d\n", code);
  return code == 200;
}

static void askRefresh() {
  refreshAskedMs = millis();
  refreshBaseAt = newestUpdatedAt();
  if (usbActive()) Serial.println("@R");
  else askRefreshOverHttp();
  drawFooter();
}

// -------------------------------------------------------------------- touch
// Raw range -> screen. Tune these if taps land in the wrong place (raw values are logged).
static const int TS_MINX = 200, TS_MAXX = 3700, TS_MINY = 240, TS_MAXY = 3800;
static const uint32_t DETAIL_TIMEOUT_MS = 60 * 1000;  // back to overview when idle

static const uint32_t HOLD_FOR_SETUP_MS = 3000;
static const int MOVE_TOL_PX = 25;
static bool pressing = false, holdShown = false, moved = false;
static uint32_t pressStart = 0;
static int pressX = 0, pressY = 0, lastX = 0, lastY = 0;

static void show(Screen next) {
  screen = next;
  tft.fillScreen(C_BG);
  drawAll();
}


static void onTap(int x, int y) {
  if (!onDetail() && y >= FOOTER_Y && x >= REFRESH_X) {  // the "updated" corner: refresh
    askRefresh();
    return;
  }
  switch (screen) {
    case OVERVIEW:
      if (!haveData || providerCount == 0 || y < CARD_Y) return;
      for (int i = 0; i < providerCount; i++) {
        int cx, w;
        cardGeom(i, cx, w);
        if (x >= cx - 3 && x < cx + w + 3) {
          detailIdx = i;
          show(DETAIL);
          return;
        }
      }
      break;
    case DETAIL:
      show(OVERVIEW);
      break;
  }
}

static void readPoint(int &x, int &y) {
  TS_Point raw = touch.getPoint();
  x = constrain(map(raw.x, TS_MINX, TS_MAXX, 0, 320), 0, 319);
  y = constrain(map(raw.y, TS_MINY, TS_MAXY, 0, 240), 0, 239);
}

// One poll, tolerant of a lossy link: a failed request is retried at once, and the
// WiFi icon turns amber only after 3 failed polls in a row (about 45 s).
static int pollFailStreak = 0;
static void pollOnce() {
  if (usbActive()) {  // USB is fresh: no need for the network
    pollFailStreak = 0;
    collectorOnline = true;
    return;
  }
  bool ok = fetchUsage();
  if (!ok) {
    delay(800);
    ok = fetchUsage();
  }
  pollFailStreak = ok ? 0 : pollFailStreak + 1;
  collectorOnline = pollFailStreak < 3 && (ok || haveData);
}

// Tap and swipe act on release. Holding still for 3 s opens WiFi setup (hint after 1 s).
static void handleTouch() {
  uint32_t nowMs = millis();
  if (touch.touched()) {
    if (!pressing) {
      if (nowMs - lastTouchMs < 250) return;  // debounce
      pressing = true;
      holdShown = false;
      moved = false;
      pressStart = nowMs;
      readPoint(pressX, pressY);
      lastX = pressX;
      lastY = pressY;
      return;
    }
    TS_Point raw = touch.getPoint();
    if (raw.z >= 400) readPoint(lastX, lastY);  // firm contact only: edges of a touch are noisy
    if (abs(lastX - pressX) > MOVE_TOL_PX || abs(lastY - pressY) > MOVE_TOL_PX) moved = true;
    uint32_t held = nowMs - pressStart;
    if (!moved && held > 1000 && !holdShown) {
      holdShown = true;
      message("Keep holding to set up WiFi", "release to cancel");
    }
    if (!moved && held >= HOLD_FOR_SETUP_MS) {
      pressing = false;
      lastTouchMs = nowMs;
      openWiFiSetup();
      collectorPort = 0;  // new network: look for the collector again
      pollOnce();
      lastFetch = millis();
      show(OVERVIEW);
    }
    return;
  }
  if (!pressing) return;
  pressing = false;
  lastTouchMs = nowMs;
  int dx = lastX - pressX, dy = lastY - pressY;
  Serial.printf("touch %d,%d -> %d,%d\n", pressX, pressY, lastX, lastY);
  if (holdShown) {  // let go before 3 s: back to the dashboard
    show(screen);
    return;
  }
  (void)dx; (void)dy;  // a drag is not a tap
  if (!moved) onTap(pressX, pressY);
}

// -------------------------------------------------------------------- main
void setup() {
  Serial.setRxBufferSize(4096);  // a USB data line is ~0.6 KB
  Serial.begin(115200);
  pinMode(TFT_BL, OUTPUT);
  digitalWrite(TFT_BL, TFT_BACKLIGHT_ON);
  tft.init();
  tft.setRotation(1);  // landscape 320x240
  initColours();
  tft.fillScreen(C_BG);

  touchSpi.begin(XPT_CLK, XPT_MISO, XPT_MOSI, XPT_CS);
  touch.begin(touchSpi);
  touch.setRotation(1);

  setenv("TZ", TZ_INFO, 1);
  tzset();
  setupWiFi();
  MDNS.begin("ai-usage-display");
  configTzTime(TZ_INFO, "pool.ntp.org", "time.google.com");
  if (!usbActive()) message("looking for the collector...");

  pollOnce();
  lastFetch = millis();
  tft.fillScreen(C_BG);
  drawAll();
}

void loop() {
  handleTouch();

  // The footer says "refreshing..." from the tap until the answer (or until the timeout,
  // which is the case this catches: no new data arrived to trigger a redraw).
  static bool wasRefreshBusy = false;
  if (refreshBusy() != wasRefreshBusy) {
    wasRefreshBusy = refreshBusy();
    drawFooter();
  }

  static bool wasUsb = false;  // across loops, to catch USB going quiet
  bool gotUsb = readUsb();
  bool nowUsb = usbActive();
  if (gotUsb) {  // fresh data over USB: redraw now (it arrives every few seconds)
    collectorOnline = true;
    pollFailStreak = 0;
    int before = providerCount;
    if (screen == DETAIL && detailIdx >= providerCount) screen = OVERVIEW;
    if (providerCount != before) tft.fillScreen(C_BG);
    drawAll();
  } else if (wasUsb && !nowUsb) {  // USB went quiet: fall back to WiFi now
    Serial.println("usb: no data, using WiFi");
    lastFetch = millis() - FETCH_MS;
  }
  wasUsb = nowUsb;

  if (onDetail() && millis() - lastTouchMs > DETAIL_TIMEOUT_MS) show(OVERVIEW);

  // once a minute: clock, countdowns, staleness
  if (timeValid()) {
    time_t now = time(nullptr);
    struct tm tm;
    localtime_r(&now, &tm);
    if (tm.tm_min != lastDrawnMinute) {
      lastDrawnMinute = tm.tm_min;
      drawAll();
    }
  }

  // While USB is fresh the network is not needed at all: never block the loop on it.
  if (millis() - lastFetch >= FETCH_MS && !nowUsb) {
    lastFetch = millis();
    reconnectWiFi();
    int before = providerCount;
    pollOnce();
    if (screen == DETAIL && detailIdx >= providerCount) screen = OVERVIEW;
    if (providerCount != before) tft.fillScreen(C_BG);
    drawAll();
  }
  delay(30);
}
