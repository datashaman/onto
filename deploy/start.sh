set -eu
ONTO_OAUTH_CLIENT_ID=$(cat /run/secrets/client_id)
ONTO_OAUTH_CLIENT_SECRET=$(cat /run/secrets/client_secret)
export ONTO_OAUTH_CLIENT_ID ONTO_OAUTH_CLIENT_SECRET
if [ -f /project/oauth-ca.pem ]; then export ONTO_OAUTH_CA=/project/oauth-ca.pem; fi
if [ -f /run/secrets/stripe ]; then
    ONTO_STRIPE_TEST_KEY=$(cat /run/secrets/stripe)
    export ONTO_STRIPE_TEST_KEY
fi
exec onto "$@"
