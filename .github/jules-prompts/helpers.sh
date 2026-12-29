#!/usr/bin/env bash
set -euo pipefail

# jules_create_session — create a Jules API session with retry and error handling
#
# Usage: jules_create_session <prompt_file> <title> <branch> [automation_mode]
#
# Required env vars: JULES_API_URL, JULES_API_KEY, JULES_SOURCE
#
# Retry policy: retries on 5xx, 429 (rate limit), or connection failures. Other 4xx fail immediately.
jules_create_session() {
  local PROMPT_FILE="$1" TITLE="$2" BRANCH="$3" MODE="${4-}"

  # Validate prompt file exists before doing anything
  if [[ ! -f "$PROMPT_FILE" ]]; then
    echo "::error::Prompt file not found: $PROMPT_FILE"
    return 1
  fi

  local PROMPT
  PROMPT=$(cat "$PROMPT_FILE")

  local PAYLOAD
  if [[ -n "$MODE" ]]; then
    PAYLOAD=$(jq -n \
      --arg title "$TITLE" \
      --arg prompt "$PROMPT" \
      --arg source "$JULES_SOURCE" \
      --arg branch "$BRANCH" \
      --arg mode "$MODE" \
      '{title: $title, prompt: $prompt, sourceContext: {source: $source, githubRepoContext: {startingBranch: $branch}}, automationMode: $mode}')
  else
    PAYLOAD=$(jq -n \
      --arg title "$TITLE" \
      --arg prompt "$PROMPT" \
      --arg source "$JULES_SOURCE" \
      --arg branch "$BRANCH" \
      '{title: $title, prompt: $prompt, sourceContext: {source: $source, githubRepoContext: {startingBranch: $branch}}}')
  fi

  local HTTP_CODE RESPONSE BODY ATTEMPT CURL_EXIT
  for ATTEMPT in 1 2; do
    CURL_EXIT=0
    RESPONSE=$(curl -s --connect-timeout 10 --max-time 60 -w "\n%{http_code}" \
      -X POST "$JULES_API_URL/sessions" \
      -H "Content-Type: application/json" \
      -H "X-Goog-Api-Key: $JULES_API_KEY" \
      -d "$PAYLOAD") || CURL_EXIT=$?

    case "$CURL_EXIT" in
      0)
        HTTP_CODE=${RESPONSE##*$'\n'}
        BODY=${RESPONSE%$'\n'*}
        ;;
      6|7) HTTP_CODE=000 ;;
      *)
        # A timeout or truncated response may follow a successful POST.
        echo "::error::Jules request failed (curl exit $CURL_EXIT)"
        return 1
        ;;
    esac

    case "$HTTP_CODE" in
      2[0-9][0-9])
        if ! printf '%s' "$BODY" | jq -es 'length == 1 and (.[0] | type == "object" and (.id // .name | strings | length > 0))' >/dev/null 2>&1; then
          echo "::error::Invalid Jules session response"
          return 1
        fi
        printf '%s\n' "$BODY"
        return 0
        ;;
      000|429|5[0-9][0-9])
        if [[ "$ATTEMPT" == 1 ]]; then
          echo "::warning::Jules API returned HTTP $HTTP_CODE — retrying in 60s"
          sleep 60
          continue
        fi
        echo "::error::Jules API failed after retry (HTTP $HTTP_CODE)"
        return 1
        ;;
      *)
        echo "::error::Jules API returned HTTP $HTTP_CODE (not retryable)"
        return 1
        ;;
    esac
  done
}
