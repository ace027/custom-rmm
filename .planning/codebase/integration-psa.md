# Integration: rmm → psa

Computed in code by `/triad:map --bridge psa` on 2026-12-18. Calls: the HTTP requests rmm makes; routes: what psa serves (code, fastapi and OpenAPI spec).

**Summary:** 0 endpoint(s) matched, 0 missing on psa, 0 with a method mismatch, 729 psa endpoint(s) rmm does not call. 0 call site(s), 1088 route(s).

## Missing on psa

_None._

## Method mismatch

_None._

## Unused psa endpoints

| Method | Path | Defined in |
|---|---|---|
| GET | `/requiredresourceaccess` | `backend/app/onboarding.py` |
| GET | `/signinaudience` | `backend/app/onboarding.py` |
| GET | `/web` | `backend/app/onboarding.py` |
| POST | `/:param/revoke` | `backend/app/routers/api_keys.py` |
| GET | `/organizations/:param/assets` | `backend/app/routers/assets.py` |
| GET | `/assets/:param` | `backend/app/routers/assets.py` |
| PUT | `/assets/:param/overrides/:param` | `backend/app/routers/assets.py` |
| DELETE | `/assets/:param/overrides/:param` | `backend/app/routers/assets.py` |
| PUT | `/organizations/:param/assets-sharing` | `backend/app/routers/assets.py` |
| GET | `/reports/warranty` | `backend/app/routers/assets.py` |
| GET | `/reports/warranty.csv` | `backend/app/routers/assets.py` |
| GET | `/rules` | `backend/app/routers/automation.py` |
| POST | `/rules` | `backend/app/routers/automation.py` |
| POST | `/rules/test` | `backend/app/routers/automation.py` |
| PATCH | `/rules/:param` | `backend/app/routers/automation.py` |
| POST | `/rules/:param/archive` | `backend/app/routers/automation.py` |
| GET | `/rules/:param/runs` | `backend/app/routers/automation.py` |
| GET | `/billing/work-types` | `backend/app/routers/billing.py` |
| PATCH | `/billing/work-types/:param` | `backend/app/routers/billing.py` |
| GET | `/organizations/:param/billing` | `backend/app/routers/billing.py` |
| PATCH | `/organizations/:param/billing` | `backend/app/routers/billing.py` |
| PUT | `/organizations/:param/billing/rates/:param` | `backend/app/routers/billing.py` |
| DELETE | `/organizations/:param/billing/rates/:param` | `backend/app/routers/billing.py` |
| GET | `/products` | `backend/app/routers/billing.py` |
| POST | `/products` | `backend/app/routers/billing.py` |
| PATCH | `/products/:param` | `backend/app/routers/billing.py` |
| POST | `/products/:param/archive` | `backend/app/routers/billing.py` |
| POST | `/products/:param/unarchive` | `backend/app/routers/billing.py` |
| GET | `/agreements` | `backend/app/routers/billing.py` |
| POST | `/agreements` | `backend/app/routers/billing.py` |
| GET | `/agreements/:param` | `backend/app/routers/billing.py` |
| PATCH | `/agreements/:param` | `backend/app/routers/billing.py` |
| GET | `/agreements/:param/quantity-log` | `backend/app/routers/billing.py` |
| GET | `/agreements/:param/device-count` | `backend/app/routers/billing.py` |
| GET | `/product-charges` | `backend/app/routers/billing.py` |
| POST | `/product-charges` | `backend/app/routers/billing.py` |
| POST | `/product-charges/:param/void` | `backend/app/routers/billing.py` |
| GET | `/settings` | `backend/app/routers/config.py` |
| PATCH | `/settings` | `backend/app/routers/config.py` |
| GET | `/mail/status` | `backend/app/routers/config.py` |
| GET | `/credit-memos` | `backend/app/routers/credit_memos.py` |
| POST | `/credit-memos` | `backend/app/routers/credit_memos.py` |
| GET | `/credit-memos/:param` | `backend/app/routers/credit_memos.py` |
| POST | `/credit-memos/:param/apply` | `backend/app/routers/credit_memos.py` |
| POST | `/credit-memos/:param/void` | `backend/app/routers/credit_memos.py` |
| POST | `/credit-memo-applications/:param/void` | `backend/app/routers/credit_memos.py` |
| GET | `/crm/leads` | `backend/app/routers/crm.py` |
| POST | `/crm/leads` | `backend/app/routers/crm.py` |
| PATCH | `/crm/leads/:param` | `backend/app/routers/crm.py` |
| POST | `/crm/leads/:param/convert` | `backend/app/routers/crm.py` |
| GET | `/crm/opportunities` | `backend/app/routers/crm.py` |
| POST | `/crm/opportunities` | `backend/app/routers/crm.py` |
| GET | `/crm/opportunities/:param` | `backend/app/routers/crm.py` |
| PATCH | `/crm/opportunities/:param` | `backend/app/routers/crm.py` |
| POST | `/crm/opportunities/:param/stage` | `backend/app/routers/crm.py` |
| POST | `/crm/opportunities/:param/quote` | `backend/app/routers/crm.py` |
| GET | `/crm/forecast` | `backend/app/routers/crm.py` |
| GET | `/crm/stages` | `backend/app/routers/crm.py` |
| POST | `/crm/stages` | `backend/app/routers/crm.py` |
| PATCH | `/crm/stages/:param` | `backend/app/routers/crm.py` |
| | 669 more | |

## Matched

_None._

## Limits

- Calls are found from URLs written in the code (fetch, axios and other HTTP clients, requests, Go net/http). A URL built elsewhere and passed in a variable is not seen; check the client module that wraps the API by hand.
- Paths are compared with each parameter as `:param`. A prefix only one side has (a mount point, a base URL path) is allowed and shown. Query strings and bodies are not compared.
- Routes come from the server's code where its framework is recognised, and from any OpenAPI or Swagger file. With neither, every call shows as missing.
