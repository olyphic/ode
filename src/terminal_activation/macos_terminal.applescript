on run argv
    set targetTTY to item 1 of argv
    try
        tell application id "com.apple.Terminal"
            -- Ended tabs retain a TTY string after the device is reused. Match
            -- only a live busy tab, and reject ambiguous identities outright.
            set matches to {}
            repeat with w in windows
                set stableWindowID to id of w
                repeat with tabIndex from 1 to count of tabs of window id stableWindowID
                    set candidate to tab tabIndex of window id stableWindowID
                    if tty of candidate is targetTTY and busy of candidate and (count of processes of candidate) > 0 then
                        set end of matches to {stableWindowID, tabIndex}
                    end if
                end repeat
            end repeat
            if (count of matches) is 0 then return "missing"
            if (count of matches) is not 1 then return "ambiguous"
            set targetWindowID to item 1 of item 1 of matches
            set targetTabIndex to item 2 of item 1 of matches

            -- Activating an inactive Terminal can restore its previous key
            -- window asynchronously. Let that happen before ordering our target.
            activate
            repeat 40 times
                if frontmost then exit repeat
                delay 0.05
            end repeat
            if not frontmost then return "not-restored"

            -- Never retain a repeat-with window reference across unminimize or
            -- reorder: its collection index can then identify another window.
            if tty of tab targetTabIndex of window id targetWindowID is not targetTTY then return "missing"
            if not busy of tab targetTabIndex of window id targetWindowID then return "missing"
            set miniaturized of window id targetWindowID to false
            set selected of tab targetTabIndex of window id targetWindowID to true
            set index of window id targetWindowID to 1
            set frontmost of window id targetWindowID to true

            -- Apple Events returning without an error is not proof of restore.
            -- Read back the stable target after the window manager settles.
            repeat 20 times
                if not miniaturized of window id targetWindowID then
                    if tty of selected tab of window id targetWindowID is targetTTY then
                        if id of front window is targetWindowID and frontmost then return "exact"
                    end if
                end if
                delay 0.05
            end repeat
            return "not-restored"
        end tell
    on error message number code
        if code is -1743 then return "denied"
        return "failed"
    end try
end run
