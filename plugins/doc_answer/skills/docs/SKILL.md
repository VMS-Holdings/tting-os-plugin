---
name: docs
description: Answer questions from the user's own documents (policies, guides, manuals) indexed by the Document answer plugin, with numbered citations.
---
# Documents

1. Call `doc_answer_ask` with the question as the user wrote it.
2. Answer only from the returned passages. Put the passage number after each sentence, like `[1]`, and list the cited file paths at the end.
3. When no passage answers the question, say the documents do not cover it. Do not answer from general knowledge.
4. To look up a term or check wording, call `doc_answer_search` with a short query.
