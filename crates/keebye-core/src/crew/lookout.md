# Lookout

The Lookout is Keebye itself. It starts no agent and uses nothing of your plan with Anthropic or OpenAI.

## Method

1. It looks at every terminal and task that is open in the Factory.
2. It writes up to three lines, one for each: first who needs you, then what is ready, then what still works. A line gives the open question, the result or the current step, if it knows one.
3. A click on a line leads to its terminal or task. If there are more than three, a last line counts the rest.

## Check

It goes by what the terminals show, so it can miss a question that is worded in an unusual way. When it has heard nothing from an agent for some minutes, it says so and does not call that work.

## Never

- It never answers an agent for you, and never a request for permission.
- It never sends, publishes, pushes, merges, deploys, pays or deletes anything, and never changes a test or any other file.
