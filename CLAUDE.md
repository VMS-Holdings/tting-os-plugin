# CLAUDE.md

tting-task-manager 플러그인 레포에서 일하는 AI 에이전트의 가이드다. 플러그인 체계의 설계 정본은 workspace `docs/main/tting-task-manager/20261213_design/04-plugins.md` 다(workspace 의 `main/tting-task-manager-plugin` 으로 체크아웃했다면 `../../docs/main/tting-task-manager-plugin/INDEX.md` 부터 읽는다).

- 플러그인은 `plugins/<id>/` 하나에 하나. 최소 예제 `plugins/hello`(Rust) 를 복사해 시작한다. 예제는 hello 하나만 둔다.
- 사람에게 보이는 글은 모두 `$t:<키>` 로 두고 `locales/` 에 7개 언어(en · ja · zh-Hans · ko · es · fr · pt-BR)를 모두 쓴다. 하나라도 빠지면 릴리스에서 빠진다.
- 비밀값 · 키 파일 · `.env` 를 커밋하지 않는다. 플러그인 비밀은 `"type": "secret"` 설정으로 선언하거나, 화면에서 받은 키는 `host.set_secret` 으로 앱에 맡긴다. 읽는 것은 어느 쪽이든 `host.secret` 뿐이다.
- 스크립트는 Node 22 표준 라이브러리만 쓴다(의존성 없음). 고친 뒤 `npm test` · `npm run check` 를 통과시킨다.
