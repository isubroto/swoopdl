# Website responsive review

**Verdict**  
The developer documentation heading ran off a 320 px screen. The shared styles now let text reflow at narrow widths.

**Scope**  
Static HTML, CSS, and JavaScript. Reviewed all 83 rendered website pages, focusing on finding a download and reaching help or developer documentation. Checked 320, 375, 412, 667, 768, 1024, 1280, and 1920 px layouts in Chromium, WebKit, and Firefox. The matrix includes light and dark mode, Arabic, Bangla, French, and a 640 CSS px viewport with device scale 2 to model 200% reflow on a 1280 px screen.

**Score**  
Before 19/24. Task path 3, truth 4, native fit 3, states and input 3, access 2, specificity 4.  
After 22/24. Task path 4, truth 4, native fit 4, states and input 3, access 3, specificity 4.

**Fixed**

- The shared mobile heading size now scales with available width. Long labels and buttons can wrap. The 320 px developer landing page now shows the full heading inside its gutter.
- Bangla, Assamese, and Devanagari headings use normal letter spacing and more line height. The mobile menu aligns with the reading direction and can scroll on short landscape screens.
- Language search inputs use at least 16 px. The language dialog title can wrap without pushing the close button outside the dialog.

**Verification**  
All 996 page and profile combinations passed the text clipping and horizontal overflow sweep. The mobile menu, keyboard dismissal, language dialog, and directory search passed on small, RTL, and landscape profiles. The wiring check retained 84 links and 8 IDs. The detector was run before and after. The before and after captures and geometry results are in `target/responsive-audit/`.

**Not checked**  
Performance was not profiled. Physical devices, OS text scaling, and a screen reader session were outside the verification environment. Code blocks and wide tables keep their own horizontal scroll.
