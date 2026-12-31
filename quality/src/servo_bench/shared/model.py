"""The model that everything here uses, and what it costs."""

from __future__ import annotations

from typing import Any

PROVIDER = "opencode-go"
MODEL_ID = "deepseek-v4.1-flash"
MODEL = f"{PROVIDER}/{MODEL_ID}"
KEY = "OPENCODE_API_KEY"

# Fixed here, so that two runs are priced alike and a run needs no catalog.
PROVIDERS: dict[str, Any] = {
    PROVIDER: {
        "preset": PROVIDER,
        "api_key_env": KEY,
        "models": {
            MODEL_ID: {
                "context_window": 1_000_000,
                "pricing": {"input_per_mtok": 0.15, "output_per_mtok": 0.6},
                "caching": {"read_per_mtok": 0.003},
            }
        },
    }
}
# The same for OpenCode, which knows the provider and its address by itself.
OPENCODE_PROVIDERS: dict[str, Any] = {
    PROVIDER: {
        "options": {"apiKey": f"{{env:{KEY}}}"},
        "models": {MODEL_ID: {"cost": {"input": 0.15, "output": 0.6, "cache_read": 0.003}}},
    }
}
