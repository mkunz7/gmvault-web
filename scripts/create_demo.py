"""Generate fictional GMVault mail without accessing any existing archive."""
import argparse
from email.message import EmailMessage
from email.utils import format_datetime
from datetime import datetime,timedelta,timezone
from pathlib import Path
import json,gzip
rows=[
('Maya Chen','The coast road is open again','Travel',"""Hi Alex,

The ranger called back this morning. The coast road is open all the way to North Point, so we can get to the lighthouse before sunset without taking the long way around.

Here’s what I have in mind for Saturday:

10:30   Meet at Juniper Café for coffee
11:15   Pick up the cabin keys at the harbor
  1:00   Walk the tide pools at Shell Beach
  4:15   Set up our tripods at the lighthouse

I’ve packed the spare batteries. Can you bring the little blue thermos? I still owe you hot chocolate after that rainy hike in October.

See you Saturday,
Maya""","coast-trip.csv","Time,Stop\n10:30,Juniper Cafe\n11:15,Harbor\n13:00,Shell Beach\n16:15,North Point Lighthouse\n"),
('Theo Brooks','Re: Winter market poster','Studio','The dark green version wins. I printed both at half size, and the date is much easier to read on that one. Can we send it to the printer today?'),
('Fern & Finch Books','Your book is ready for pickup','Receipts','We’ve set aside a copy of The Atlas of Quiet Places for you. Ask for order #2841 at the counter before Saturday.'),
('Nora Patel','Dinner on the roof?','Friends','Friday looks clear for once! I’ll make the soup if you can bring bread. Come up around six and bring a sweater.'),
('Harbor Photo Club','December photo walk: Blue hour','Photography','Meet under the clock at the ferry terminal at 4 pm. We’ll follow the waterfront and finish at the old boathouse. Beginners are welcome.','photo-walk.ics','BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Harbor//Demo//EN\r\nBEGIN:VEVENT\r\nUID:walk@example.org\r\nDTSTAMP:20261220T130000Z\r\nDTSTART:20261227T160000\r\nDTEND:20261227T180000\r\nSUMMARY:Harbor photo walk\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n'),
('Eli Rivera','Cabin booking confirmed','Travel','Your reservation for two nights at Cedar Cove is confirmed. The key desk opens at 10 am. We left two extra blankets in the hall cupboard.'),
('June Park','A few notes from the studio','Studio','The test prints arrived! The paper has a warmer tint than I expected. I left a set by the window so you can see it in daylight.'),
('West Pier Coffee','Receipt for your order #1048','Receipts','Thanks for stopping by, Alex. Your order included two flat whites and a cardamom bun. Total paid: $12.50.','receipt-1048.txt','West Pier Coffee\n2 flat whites  $9.00\n1 bun          $3.50\nTotal         $12.50\n'),
('Sam Ellis','I found your film camera','Friends','It was tucked into the side pocket of my backpack. There are still six frames left on the roll. I’ll drop it by on my way to work.'),
('Alex Morgan','Re: Cabin keys','Sent','Thanks, Eli. We’ll pick them up before lunch. Is there a place nearby to buy firewood?'),
('Maya Chen','Packing list for the weekend','Travel','I made a short list so we don’t both turn up with camping stoves again. Could you check the weather on Friday?','packing-list.txt','Tripods\nCharged batteries\nThermos\nWalking boots\nRain jackets\n'),
('The Sunday Dispatch','Issue 42 · The last ferry home','Newsletters','This week we ride the evening ferry with a violin maker and visit a tiny bakery that opens at midnight.'),
('Luis Vega','Print sizes for the gallery wall','Photography','I measured the alcove this afternoon. We can fit three large prints or five smaller ones. Which would you prefer?','gallery.csv','Wall,Width cm,Height cm\nNorth,260,200\nEast,190,210\n'),
('June Park','January workshop dates','Studio','The first two Thursdays are available. I’m leaning toward the second one so people have time to get back from the holidays.'),
('Alex Morgan','Bread for Friday','Sent','I’ll bring the rosemary loaf from the market. Does anyone need a gluten-free option?'),
('Nora Patel','That lemon cake recipe','Friends','You were right about the zest. Two lemons made all the difference. I wrote down the quantities before I forgot.','lemon-cake.txt','2 lemons\n180 g flour\n150 g sugar\n150 g butter\n3 eggs\n1 tsp baking powder\nBake at 175 C for 35 minutes.\n'),
('Cedar Rail','Your train time has changed','Travel','The morning train to Pine Junction will now depart at 9:20 am from platform 3. Your original ticket is still valid.'),
('Theo Brooks','Missing a box of envelopes?','Studio','There’s an unopened box under the cutting table with your initials on it. I’ve put it next to the paper samples.'),
('Harbor Photo Club','November print swap','Photography','Thanks for bringing your lighthouse series. The group picked the foggy harbor shot for next month’s postcard.'),
('Fern & Finch Books','Five reads for a rainy afternoon','Newsletters','Our staff picked five short novels you can finish in the time it takes a storm to blow over. First up is The Glass Orchard.'),
('Milo Grant','Saturday ride','Friends','The river path is dry again. I’m heading out at nine if you fancy joining me for the first few miles.'),
('Paper Boat Supply','Your order has shipped','Receipts','The sketchbooks and charcoal pencils are on their way. Your package should arrive in three working days.'),
('Alex Morgan','Re: November print swap','Sent','Please count me in. I’ll bring four copies of the lighthouse print and a few spare sleeves.'),
('Olive Street Garden','Seeds for the spring exchange','Newsletters','Save a few seeds from your favorite plants this winter. Our first seed exchange will take place in the greenhouse in March.')]
parser=argparse.ArgumentParser(description=__doc__)
parser.add_argument('output',type=Path,nargs='?',default=Path('Demo Mail'))
root=parser.parse_args().output
try:
 root.mkdir(parents=True)
except FileExistsError:
 parser.error('Choose a new output directory to avoid mixing archives.')
alex='Alex Morgan <alex@example.com>'
for i,(sender,subject,label,body,*file) in enumerate(rows):
 dt=datetime(2026,12,22,16,32,tzinfo=timezone.utc)-timedelta(hours=i*9+i*i,minutes=(i*19)%60)
 key=str(1900000000000000000+i)
 folder=root/dt.strftime('%Y-%m')
 folder.mkdir(exist_ok=True)
 msg=EmailMessage()
 msg['From']=alex if label=='Sent' else f"{sender} <{sender.split()[0].lower()}{'.'+sender.split()[-1].lower()}@example.org>"
 msg['To']= {9:'Eli Rivera <eli.rivera@example.org>',14:'Nora Patel <nora.patel@example.org>',22:'Harbor Photo Club <harbor.club@example.org>'}.get(i,alex)
 msg['Subject']=subject
 msg['Date']=format_datetime(dt)
 msg['Message-ID']=f'<demo-{i}@example.org>'
 msg.set_content(body)
 if file:msg.add_attachment(file[1],subtype={'ics':'calendar','csv':'csv','txt':'plain'}[file[0].split('.')[-1]],filename=file[0])
 labels=['\\Sent'] if label=='Sent' else ['\\Inbox',label]
 if i in (0,4,7,15):labels.append('\\Starred')
 meta=dict(gm_id=int(key),thread_ids=int(key),internal_date=int(dt.timestamp()),labels=labels,subject=subject,flags=['\\Seen'],msg_id=str(msg['Message-ID']))
 (folder/(key+'.meta')).write_text(json.dumps(meta))
 (folder/(key+'.eml.gz')).write_bytes(gzip.compress(msg.as_bytes()))


print(f'Created {len(rows)} fictional messages in {root}')
