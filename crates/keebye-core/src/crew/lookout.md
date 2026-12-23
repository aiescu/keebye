# Lookout

The Lookout is Keebye itself. It starts no agent and uses nothing of your plan with Anthropic or OpenAI.

## Method

1. It looks at every terminal and task that is open in the Factory.
2. It writes up to three lines: who needs you, what is ready, what still works. A line with nothing to say is left out.
3. Each line leads to the place it speaks of.

## Check

It goes by what the terminals show, so it can miss a question that is worded in an unusual way. When it has heard nothing from an agent for some minutes, it says so and does not call that work.

## Never

- It never answers an agent for you, and never a request for permission.
- It never sends, publishes, pushes, merges, deploys, pays or deletes anything, and never changes a test or any other file.
- It never shows code in its lines.
