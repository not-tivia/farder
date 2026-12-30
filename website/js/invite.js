/**
 * invite.js — Parse invite URL and handle deep link launch for Farder
 *
 * URL format:  farder.xyz/join/ENCODED_TOKEN
 * Example:     farder.xyz/join/cGxheS5mYXJkZXIuZ2c6NDQzNS9BYkMxMjN4WQ
 *
 * ENCODED_TOKEN is URL-safe base64 (no padding) of either:
 *   - "server_address/invite_code"  (direct server invite)
 *   - "farder://..."                (relay or full deep link — self-describing)
 * Deep link:   farder://play.farder.xyz:4435/AbC123xY
 *              farder://relay/1.2.3.4:4433/aabb/ccdd/CODE
 */

(function () {
  "use strict";

  /**
   * Parse the URL to extract invite info.
   *
   * Primary format: /join/ENCODED_TOKEN
   *   where ENCODED_TOKEN is URL-safe base64 (no padding) of either:
   *     - "server_address/invite_code"  -> returns { server, code }
   *     - "farder://..."               -> returns { deepLink }  (relay / self-describing)
   *
   * Fallback: ?server=...&code=... query string form -> returns { server, code }.
   *
   * Returns { server, code }, { deepLink }, or null if the URL doesn't match.
   */
  function parseInviteUrl() {
    var path = window.location.pathname;

    // /join/ENCODED_TOKEN
    var joinMatch = path.match(/\/join\/([A-Za-z0-9_-]+)/);
    if (joinMatch) {
      try {
        var b64 = joinMatch[1].replace(/-/g, '+').replace(/_/g, '/');
        while (b64.length % 4) b64 += '=';
        var decoded = atob(b64);
        if (decoded.indexOf('farder://') === 0) {
          return { deepLink: decoded };           // relay (or any full) deep link
        }
        var slashIdx = decoded.indexOf('/');
        if (slashIdx > 0) {
          return {
            server: decoded.substring(0, slashIdx),
            code: decoded.substring(slashIdx + 1)
          };
        }
      } catch(e) {}
    }

    // Fallback: query params ?server=&code=
    var params = new URLSearchParams(window.location.search);
    var server = params.get('server');
    var code = params.get('code');
    if (server && code) {
      return { server: server, code: code };
    }

    return null;
  }

  /**
   * Build the deep link URI for the Farder desktop client.
   * farder://SERVER_ADDRESS/INVITE_CODE
   */
  function buildDeepLink(server, code) {
    return "farder://" + server + "/" + encodeURIComponent(code);
  }

  /**
   * Attempt to open the deep link, then fall back gracefully.
   * Browsers don't give us a reliable error callback when a protocol handler
   * is missing, so we use a short timeout heuristic: if the page is still
   * focused after ~1.5 s the app probably didn't open.
   */
  function tryOpenDeepLink(deepLink, statusEl, byItself) {
    // Defense-in-depth: only ever open farder:// deep links (never javascript:, etc.).
    if (typeof deepLink !== "string" || deepLink.indexOf("farder://") !== 0) {
      statusEl.textContent = "Invalid invite link.";
      statusEl.className = "invite-status error";
      return;
    }

    statusEl.textContent = "Opening Farder…";
    statusEl.className = "invite-status";

    var iframe = document.createElement("iframe");
    iframe.style.display = "none";
    document.body.appendChild(iframe);

    // The iframe trick works on most browsers without triggering a navigation.
    // If that fails (e.g. Firefox blocks it), fall back to location.href.
    try {
      iframe.src = deepLink;
    } catch (e) {
      window.location.href = deepLink;
    }

    var opened = false;

    var blurHandler = function () {
      opened = true;
      statusEl.textContent = "Farder opened! Check your taskbar.";
      statusEl.className = "invite-status success";
      window.removeEventListener("blur", blurHandler);
    };

    window.addEventListener("blur", blurHandler);

    setTimeout(function () {
      window.removeEventListener("blur", blurHandler);
      document.body.removeChild(iframe);

      if (!opened) {
        // Not the same as "not installed": many browsers open an app only after a click.
        statusEl.textContent = byItself
          ? "If Farder did not open, press “Open in Farder”. No Farder yet? Press “Download Farder”."
          : "Farder did not open. If it is not on this computer yet, press “Download Farder”.";
        statusEl.className = "invite-status";
        if (byItself) return;
        var dlBtn = document.getElementById("btn-download");
        if (dlBtn) {
          dlBtn.classList.add("btn-blue");
          dlBtn.classList.remove("btn-primary");
          dlBtn.scrollIntoView({ behavior: "smooth", block: "center" });
        }
      }
    }, 1800);
  }

  /**
   * Render the "valid invite" UI into #invite-content.
   *
   * @param {Element} container    - The #invite-content element.
   * @param {string|null} server   - Server address (null for relay/self-describing invites).
   * @param {string|null} code     - Invite code (null for relay/self-describing invites).
   * @param {string|null} deepLink - Pre-built deep link URI (takes priority over server+code).
   */
  function renderValidInvite(container, server, code, deepLink) {
    deepLink = deepLink || buildDeepLink(server, code);

    // For relay invites the server address is embedded in the deep link itself —
    // there is no user-friendly address/code to display.
    var headerHtml;
    if (server) {
      headerHtml =
        '<div class="invite-header">' +
          '<div class="invite-server-icon">&#x1F310;</div>' +
          '<div class="invite-heading">You’ve been invited to a Farder server!</div>' +
          '<div class="invite-subheading">Server: <strong>' + escapeHtml(server) + "</strong></div>" +
        "</div>" +
        '<div class="invite-code-display">' +
          '<div class="invite-code-label">Invite code</div>' +
          '<div class="invite-code-value">' + escapeHtml(code) + "</div>" +
        "</div>" +
        '<hr class="invite-separator">';
    } else {
      headerHtml =
        '<div class="invite-header">' +
          '<div class="invite-server-icon">&#x1F310;</div>' +
          '<div class="invite-heading">You’ve been invited to a Farder server!</div>' +
        "</div>" +
        '<hr class="invite-separator">';
    }

    container.innerHTML =
      headerHtml +

      '<div class="invite-actions">' +
        '<button class="btn btn-blue" id="btn-open-farder">&#x1F680;&nbsp; Open in Farder</button>' +
        '<a href="../index.html#download" class="btn btn-primary" id="btn-download">&#x1F4BE;&nbsp; Download Farder</a>' +
        '<a href="../index.html" class="btn btn-primary btn-sm">&#x2753;&nbsp; What is Farder?</a>' +
      "</div>" +

      '<p class="invite-status" id="invite-status"></p>';

    // Wire up the "Open in Farder" button
    var openBtn = document.getElementById("btn-open-farder");
    var statusEl = document.getElementById("invite-status");

    // Android's browsers open an app only when the page itself goes to the link after a tap, not from a frame.
    var android = /Android/i.test(navigator.userAgent);
    openBtn.addEventListener("click", function () {
      if (android) window.location.href = deepLink;
      else tryOpenDeepLink(deepLink, statusEl);
    });

    // Auto-attempt on page load (only if there is an invite in the URL —
    // avoids confusing blank-page attempts)
    // Give the page a moment to finish rendering first.
    if (android) {
      statusEl.textContent = "Nothing happens? Then Farder is not on this phone. Without it, ask whoever invited you for a guest link, which works in the browser.";
      return;
    }
    if (/iPhone|iPad|Mobile/i.test(navigator.userAgent)) {
      statusEl.textContent = "Farder is an app for computers and Android phones: open this link there. Only a phone at hand? Ask whoever invited you for a guest link, which works in the browser.";
      openBtn.hidden = true;
      return;
    }
    setTimeout(function () {
      tryOpenDeepLink(deepLink, statusEl, true);
    }, 600);
  }

  /**
   * Render the "invalid / missing invite" UI into #invite-content.
   */
  function renderInvalidInvite(container) {
    container.innerHTML =
      '<div class="invite-invalid">' +
        '<div class="invite-invalid-icon">&#x274C;</div>' +
        '<div class="invite-invalid-title">Invalid invite link</div>' +
        '<div class="invite-invalid-desc">' +
          "This invite link is missing a server address or invite code.<br>" +
          "Ask the server admin to generate a new invite." +
        "</div>" +
        '<a href="../index.html" class="btn btn-primary">&#x1F3E0;&nbsp; Go to Farder homepage</a>' +
      "</div>";
  }

  /** Minimal HTML escaping to prevent XSS from URL params. */
  function escapeHtml(str) {
    return String(str)
      .replace(/&/g, "&amp;")
      .replace(/</g, "&lt;")
      .replace(/>/g, "&gt;")
      .replace(/"/g, "&quot;")
      .replace(/'/g, "&#39;");
  }

  // -- Entry point ---------------------------------------------------

  document.addEventListener("DOMContentLoaded", function () {
    var container = document.getElementById("invite-content");
    if (!container) return;

    var parsed = parseInviteUrl();

    if (parsed && parsed.deepLink) {
      renderValidInvite(container, null, null, parsed.deepLink);
    } else if (parsed && parsed.server && parsed.code) {
      renderValidInvite(container, parsed.server, parsed.code, null);
    } else {
      renderInvalidInvite(container);
    }
  });
})();
