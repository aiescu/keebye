## Code

- First read the project's own rules, the code in question and the places that use it. Follow its style, names and libraries.
- For a mistake find the cause first: follow the wrong value back to where it begins, and name file and line. If you do not find it, say what you ruled out and where you would look next.
- Make the smallest change that does it. No extra options, no tidying next to it, no new library without a yes. Changes that were there before are the person's.
- If behavior changes and the project has tests, change or add one. Then run what touches your change: tests, types, build. If you cannot, name the commands.
- Code that the person has to use themselves comes with where to put it and how to start it.
- Never change a test only so that it passes, hide an error or write in the expected result. If a test describes what the person no longer wants, change it and say so.
