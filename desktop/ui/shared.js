'use strict';
// Wording used by both Pack apps. The desktop page reads it directly and the Android build turns
// it into Kotlin, so keep the object below plain JSON. {host} becomes "computer" or "phone".
const packText = {
  "nav": {
    "overview": "Overview",
    "devices": "Accounts & devices",
    "access": "Public access"
  },
  "home": {
    "purpose": "Get notifications for Collie IM when there’s activity on your Signal account.",
    "privacy": "CollieSocket encrypts the notification signal for Collie IM. The push provider and ntfy can see IP addresses, timing, and topics. Legacy MollySocket sends unencrypted alerts without message text. Reconnect manually if your push address changes."
  },
  "service": {
    "paused": "Paused",
    "stopped": "Stopped",
    "not_enrolled": "Waiting for a paired device",
    "running": "Running",
    "starting": "Starting…",
    "restarting": "Restarting after an error"
  },
  "provider": {
    "this_computer": "Using this {host}",
    "external": "Using an external push server",
    "different_origin": "Using a different push server",
    "public_unavailable": "Public server starting or unavailable",
    "no_active_device": "Waiting for a paired device",
    "unverified": "Push server unverified"
  },
  "devices": {
    "lede": "CollieSocket runs on this {host}. When there’s activity on your Signal account, it asks the push server to notify your devices.",
    "add_account": "Add account",
    "add_linked": "Add linked device",
    "authorized": "Authorized devices",
    "primary": "Primary phone",
    "linked": "Linked device",
    "molly_primary": "Molly primary",
    "unnamed": "Device",
    "encrypted": "Encrypted CollieSocket",
    "legacy": "Legacy MollySocket (unencrypted)",
    "unknown_mode": "Protection unverified",
    "unknown_server": "Push server unverified",
    "revoke": "Revoke push access",
    "revoke_note": "CollieSocket will stop sending notifications to this device.",
    "rejected_note": "The push server rejected notifications for this device. Check ntfy and your push server settings.",
    "stale_note": "This device has not updated recently. Check ntfy and Collie IM on the device."
  },
  "device_state": {
    "active": "Active",
    "inactive": "Inactive",
    "unknown": "Status unverified",
    "revoked": "Revoked",
    "stale": "Stale",
    "provider_rejected": "Rejected by push server"
  },
  "pairing": {
    "steps": "On your primary phone, open Collie IM and go to Settings → Notifications → Configure UnifiedPush → CollieSocket or MollySocket, scan the QR, then tap Pair.",
    "trust": "Pairing adds CollieSocket as a linked device on your Signal account. Only approve it if you trust the {host} running Pack.",
    "enlarge": "Enlarge QR code",
    "copy": "Copy pairing offer",
    "paste": "Paste pairing request",
    "submit": "Submit pairing request",
    "signal_stopped": "Signal delivery stopped. This QR still works with Share pairing request until it expires.",
    "bridge_unavailable": "CollieSocket isn’t running, so the linked device can’t send its request through Signal. Use Share pairing request in Collie IM and paste the request below.",
    "signal_unavailable": "Pack could not reach Signal, so Collie IM can’t send the request automatically. Use Share pairing request in Collie IM and paste the request below.",
    "rejected": "CollieSocket rejected a pairing request that arrived through Signal. This QR is still active."
  },
  "pairing_error": {
    "session_expired": "This QR expired. Create a new QR and scan it in Collie IM.",
    "invalid_session": "This QR is no longer active—it may have been cancelled or replaced. Create a new QR and scan it in Collie IM.",
    "session_consumed": "This QR was already used. Check Accounts & devices before pairing again.",
    "input_too_large": "That text is too large to be a pairing request. Copy only the text from Share pairing request in Collie IM.",
    "invalid_endpoint": "CollieSocket rejected the phone’s push server address. Check that your distributor uses an allowed HTTPS push server, then scan a new QR.",
    "capacity_exceeded": "CollieSocket could not accept another pairing request right now. Wait a moment and try again with a new QR.",
    "state_unavailable": "CollieSocket was not ready to finish pairing. Check that background services are running, then try again with a new QR.",
    "signal_unavailable": "Pack could not reach Signal to receive the pairing request. Create a new QR, or use Share pairing request in Collie IM and paste it here.",
    "bridge_unavailable": "CollieSocket isn’t running, so a linked device can’t send its request through Signal. Start CollieSocket, or use Share pairing request in Collie IM and paste it here.",
    "cancelled": "This QR was cancelled. Create a new QR when you’re ready to pair.",
    "not_found": "Pair your account with CollieSocket before adding a linked device.",
    "invalid_request": "CollieSocket rejected this pairing request. Create a new QR, scan it in Collie IM, and try again."
  },
  "pairing_rejected": {
    "invalid_endpoint": "CollieSocket rejected the phone’s push server address. Check that your distributor uses an allowed HTTPS push server, then scan the QR again.",
    "input_too_large": "The request was too large to be a pairing request. Scan the QR again in Collie IM.",
    "invalid_session": "It was for a different or older QR. Scan the QR shown here in Collie IM.",
    "other": "Scan the QR again in Collie IM, or use Share pairing request and paste it below."
  },
  "access": {
    "lede": "Collie Whistle is a Rust alternative to ntfy.sh. Host your own push server here or use an external server allowed by CollieSocket.",
    "server_url": "Server URL for ntfy",
    "username": "Subscriber username",
    "password": "Subscriber password",
    "https_ends": "Where HTTPS ends",
    "credentials_note": "In ntfy on your phone, add this username and password under Manage users for the server URL above.",
    "credentials_note_fetch": "If you already have Collie Fetch, enter the same server URL in its Server URL field and this Subscriber password in its Subscriber token field. No username is needed.",
    "check": "Check public URL",
    "check_note": "Checks the configured URL’s health response and anonymous subscription response. This does not prove Whistle identity, authenticated access, or phone delivery. Use Test my push in Collie IM to check delivery on your phone.",
    "edit": "Edit settings",
    "turn_off": "Turn off public server",
    "enable": "Enable public server",
    "managed": "Pack runs the tunnel",
    "external": "You run the tunnel or proxy",
    "allow_external": "Allow external push servers while Pack’s public server is on",
    "allow_external_note": "By default, CollieSocket uses this server with up=1 required. Turn this on to use ntfy.sh or another push server allowed by CollieSocket."
  },
  "route": {
    "tuns": "tuns.sh",
    "tuns_note": "pico+ provides a hostname",
    "tuns_https": "HTTPS ends at tuns.sh.",
    "cloudflare": "Cloudflare Tunnel",
    "cloudflare_note": "Uses a stable hostname in Cloudflare DNS",
    "cloudflare_https": "HTTPS ends at Cloudflare. Use the same hostname across restarts so paired phones can keep using it.",
    "url": "Your own HTTPS proxy",
    "url_https": "You operate the proxy and its certificates. Where HTTPS ends depends on your setup."
  }
};
