# Identity server

Exia Connect's own copy of [anisette-v3-server](https://github.com/Dadoum/anisette-v3-server), at
`https://exia-identity.fly.dev`. Connect uses it when the first public server doesn't answer. It never sees an
Apple Account email or password, and it keeps nothing: Connect sends its identity along with each request.

Apple's libraries are downloaded while the image is built, so a cold start needs no download. The machine sleeps
when nobody uses it and wakes on the next request.

```sh
fly deploy server/identity --ha=false
```
