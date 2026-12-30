# Kuddu Chat on the internet

You need a Linux host with Docker, and a domain whose DNS record points at it. Ports 80 and 443 must be open.

```sh
cd deploy
cp env.example .env        # fill it in
docker compose up -d --build
curl https://chat.example.com/health
```

Then point the app at it, from the repository root, and build:

```sh
./server-url.sh https://chat.example.com
./dev.sh --once
```

To go back to the server on your PC: `./server-url.sh local`.

- **Back up:** `docker compose exec database pg_dump -U kuddu -Fc kuddu > kuddu.dump`. Messages and photos are all in the database.
- **Reports:** `docker compose exec server kuddu-server reports`.
- **Nearby connect and tap to add** match phones that reach the server from one network. They work on shared Wi-Fi. Phones on mobile data may not find each other, and a carrier that puts many people behind one address can show strangers as nearby.
- The push key belongs in `deploy/secrets/`, readable by the container's `nobody` user. It is not in Git.
