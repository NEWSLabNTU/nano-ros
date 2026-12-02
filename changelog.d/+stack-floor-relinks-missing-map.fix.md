`nros build` no longer fails the stack-floor check when a cleanup removed an image's build output but kept its shared compiled units: it notices the missing link map and relinks the image once.
